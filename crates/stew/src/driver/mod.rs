//! Drivers place a stew somewhere and isolate it; a site is a named driver with its
//! settings (`~/.config/stew/config.yaml`, `sites:`). The trait is small on purpose:
//! everything else (clones, git, the pushed check, the lock) is stew's code run through
//! `exec`, the same for every driver.

pub mod bento;
pub mod host;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::{DriverKind, Site};
use crate::error::{Result, fail};
use crate::paths::Paths;
use crate::proto::Port;

/// The hc session of a stew's own core, in its env on every site (`HC_SESSION`): stews
/// sharing a machine (the host, a box) each get a core of their own, which the hub's core
/// (hc's default session) adds as a machine, and their agents' `hc` reaches it.
pub fn hc_session(id: &str) -> String {
    format!("stew-{id}")
}

/// A command line to run where the stew lives, from wherever the hub runs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct ExecOpts {
    /// Fail at once on a stopped stew instead of starting it.
    pub no_start: bool,
    /// A pty (the caller has a TTY).
    pub tty: bool,
    /// Stdin is forwarded.
    pub stdin: bool,
    /// Where it runs: relative to the root (no `..`), or absolute; None: the root.
    pub cwd: Option<String>,
}

/// A command's dir as `exec` takes it: relative to the root (plain components only), or
/// absolute (e.g. under `$HOME`, for the agents' sessions).
pub fn check_cwd(cwd: &str) -> Result<()> {
    let p = Path::new(cwd);
    if cwd.is_empty()
        || p.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(fail!(
            "'{cwd}': a dir relative to the root without '..', or absolute"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The command's own exit code (128+n for a signal).
    Exited(i32),
    /// `no_start` and the stew isn't running.
    NotRunning,
    /// The stew (or the box) doesn't exist on its site.
    NoBox,
}

#[derive(Debug)]
pub struct Output {
    pub status: Status,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Status::Exited(0)
    }

    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// A one-line reason for a failure: stderr's last lines, or the status.
    pub fn reason(&self) -> String {
        let err = String::from_utf8_lossy(&self.stderr);
        let err = err.trim();
        let status = match self.status {
            Status::Exited(c) => format!("exit {c}"),
            Status::NotRunning => "not running".into(),
            Status::NoBox => "no such box or cell".into(),
        };
        if err.is_empty() {
            status
        } else {
            let tail: Vec<&str> = err.lines().rev().take(3).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            format!("{} ({status})", tail.join("; "))
        }
    }
}

pub trait Driver: Send + Sync {
    /// Makes the stew's place (bento: a cell, booting the box): true, or false when it is
    /// there already.
    fn create(&self, id: &str) -> Result<bool>;
    /// Starts it (bento: boots the box) and makes sure it is there. Warnings.
    fn start(&self, id: &str) -> Result<Vec<String>>;
    /// Stops everything that runs in it; the place stays and can be used again at once
    /// (bento: `cell stop`). Warnings (the host driver stops nothing, and says what runs).
    fn stop(&self, id: &str) -> Result<Vec<String>>;
    /// Takes it off the site, everything in it.
    fn remove(&self, id: &str) -> Result<()>;
    /// The stews the site has, each with the driver's word for its state (`up`), in one
    /// call; an error means the site is unreachable. bento lists nothing while its box is
    /// stopped.
    fn stews(&self) -> Result<BTreeMap<String, String>>;
    /// The command line that runs `argv` in the root (for `exec`, and the client's own).
    fn launch(&self, id: &str, argv: &[String], opts: &ExecOpts) -> Result<Launch>;
    /// The command line of an interactive shell in the root.
    fn enter(&self, id: &str) -> Result<Launch>;
    /// Runs `argv` with `stdin` in `cwd` (relative to the root, or absolute; None: the root)
    /// and waits (at most `timeout`).
    fn exec(
        &self,
        id: &str,
        argv: &[String],
        stdin: Option<&[u8]>,
        cwd: Option<&str>,
        no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output>;
    /// Runs `argv` in the site's base, outside every stew (bento: in the box's own
    /// namespace), and waits.
    fn exec_site(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output>;
    /// The dir that holds the stews' roots where they live (bento: `/workspace`).
    fn base(&self) -> String;
    /// A stew's root where it lives (`<base>/<id>`).
    fn root(&self, id: &str) -> Result<String> {
        crate::id::check(id)?;
        Ok(format!("{}/{id}", self.base()))
    }
    /// Its ports and their URLs, never starting it (host: none).
    fn ports(&self, id: &str) -> Result<Vec<Port>>;
    /// Whether the site is a sandbox (a box): no local path survives a stew there, and every
    /// session in its HOME is the site's to export.
    fn sandbox(&self) -> bool;
}

/// The driver for a site. `hub` is the hub's socket, which the host driver gives its stews
/// in `STEW_HUB`.
pub fn for_site(site: &Site, paths: &Paths, hub: &Path) -> Box<dyn Driver> {
    match site.driver {
        DriverKind::Bento => Box::new(bento::Bento::new("bento", site.box_name())),
        DriverKind::Host => {
            let dir = site
                .root
                .as_deref()
                .map_or_else(|| paths.home.join("projects/stews"), |r| paths.expand(r));
            Box::new(host::Host::new(dir, hub.to_path_buf()))
        }
    }
}

/// Runs a launch with `stdin` (none: empty), collecting both streams; killed (by its PID)
/// after `timeout`. The exit code is 128+n for a signal, as a shell reports it.
pub fn run(
    launch: &Launch,
    stdin: Option<&[u8]>,
    timeout: Option<Duration>,
) -> Result<(i32, Vec<u8>, Vec<u8>)> {
    let (prog, args) = launch
        .argv
        .split_first()
        .ok_or_else(|| fail!("empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(args).envs(launch.env.iter().map(|(k, v)| (k, v)));
    if let Some(cwd) = &launch.cwd {
        cmd.current_dir(cwd);
    }
    run_command(cmd, stdin, timeout)
}

/// Runs `cmd` as `run` does. It runs in a process group of its own: at `timeout` the whole
/// group gets SIGTERM (a script's trap cleans up), then SIGKILL two seconds later (a
/// grandchild, git under `sh`, would otherwise keep the pipes open and the wait going), and
/// the output is waited for at most a little longer.
pub fn run_command(
    mut cmd: Command,
    stdin: Option<&[u8]>,
    timeout: Option<Duration>,
) -> Result<(i32, Vec<u8>, Vec<u8>)> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::sync::mpsc;

    let prog = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .process_group(0);
    let mut child = cmd.spawn().map_err(|e| fail!("cannot run {prog}: {e}"))?;
    let group = child.id() as libc::pid_t;
    let kill_group = || {
        // SAFETY: plain syscalls on the group this child leads
        unsafe { libc::kill(-group, libc::SIGKILL) };
    };
    let stop_group = |child: &mut std::process::Child| {
        // SAFETY: as above
        unsafe { libc::kill(-group, libc::SIGTERM) };
        // until the whole group is gone (its subshells' traps too), or the grace is up
        let grace = Instant::now() + Duration::from_secs(2);
        while Instant::now() < grace {
            let _ = child.try_wait();
            // SAFETY: as above (signal 0 only checks)
            if unsafe { libc::kill(-group, 0) } != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        kill_group();
    };
    let reader = |mut pipe: Box<dyn Read + Send>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
        rx
    };
    let out = reader(Box::new(child.stdout.take().expect("piped")));
    let err = reader(Box::new(child.stderr.take().expect("piped")));
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }
    let deadline = timeout.map(|t| Instant::now() + t);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => {}
            Err(e) => break Err(fail!("waiting for {prog}: {e}")),
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            stop_group(&mut child);
            let _ = child.kill();
            let _ = child.wait();
            break Err(fail!(
                "{prog} took longer than {}s",
                timeout.unwrap_or_default().as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // the output: until EOF, or with a timeout until the deadline (then the group is
    // killed) and a moment more
    let collect = |rx: mpsc::Receiver<Vec<u8>>| -> Vec<u8> {
        match deadline {
            None => rx.recv().unwrap_or_default(),
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                rx.recv_timeout(left).unwrap_or_else(|_| {
                    kill_group();
                    rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
                })
            }
        }
    };
    let out = collect(out);
    let err = collect(err);
    let st = status?;
    let code = st
        .code()
        .or_else(|| st.signal().map(|n| 128 + n))
        .unwrap_or(1);
    Ok((code, out, err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_with_stdin_and_timeout() {
        let l = Launch {
            argv: vec!["sh".into(), "-c".into(), "cat; echo err >&2; exit 3".into()],
            cwd: None,
            env: vec![],
        };
        let (code, out, err) = run(&l, Some(b"hi"), None).unwrap();
        assert_eq!((code, &out[..], &err[..]), (3, &b"hi"[..], &b"err\n"[..]));
        let slow = Launch {
            argv: vec!["sleep".into(), "5".into()],
            cwd: None,
            env: vec![],
        };
        let t = Instant::now();
        assert!(run(&slow, None, Some(Duration::from_millis(200))).is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
        // a grandchild holding the pipes doesn't hold the wait past the timeout
        let held = Launch {
            argv: vec!["sh".into(), "-c".into(), "sleep 30 & sleep 30".into()],
            cwd: None,
            env: vec![],
        };
        let t = Instant::now();
        assert!(run(&held, None, Some(Duration::from_millis(300))).is_err());
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        let bg = Launch {
            argv: vec!["sh".into(), "-c".into(), "sleep 30 & echo done".into()],
            cwd: None,
            env: vec![],
        };
        let t = Instant::now();
        let (code, out, _) = run(&bg, None, Some(Duration::from_millis(500))).unwrap();
        assert_eq!((code, &out[..]), (0, &b"done\n"[..]));
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        let kill = Launch {
            argv: vec!["sh".into(), "-c".into(), "kill -9 $$".into()],
            cwd: None,
            env: vec![],
        };
        assert_eq!(run(&kill, None, None).unwrap().0, 137);
    }
}
