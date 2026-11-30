//! Drivers place a stew somewhere and isolate it; a site is a named driver with its
//! settings (`~/.config/stew/config.yaml`, `sites:`). The trait is small on purpose:
//! everything else (clones, git, the pushed check, the lock) is stew's code run through
//! `exec`, the same for every driver.

pub mod bento;
pub mod host;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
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
}

#[derive(Debug)]
pub struct Output {
    /// The command's own exit code (128+n for a signal).
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// A one-line reason for a failure: stderr's last lines, or the exit code.
    pub fn reason(&self) -> String {
        let err = String::from_utf8_lossy(&self.stderr);
        let err = err.trim();
        let status = format!("exit {}", self.code);
        if err.is_empty() {
            status
        } else {
            let tail: Vec<&str> = err.lines().rev().take(3).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            format!("{} ({status})", tail.join("; "))
        }
    }
}

/// What reads a command's stdout as it comes (`Driver::exec_site`).
pub type StdoutReader<'a> = dyn FnMut(&mut dyn BufRead) -> Result<()> + 'a;

pub trait Driver: Send + Sync {
    /// Makes the stew's place (bento: a cell, booting the box, and making it first when
    /// there is none). One that is there already is a placed stew: an error. `env`: what
    /// everything run in it gets (bento: the cell's env; a host dir has no env: ignored
    /// there, an agent gets it on its command line).
    fn create(&self, id: &str, env: &[(String, String)]) -> Result<()>;
    /// Starts it (bento: boots the box) and makes sure it is there. Warnings.
    fn start(&self, id: &str) -> Result<Vec<String>>;
    /// Stops what runs in it, its own hc core and the agents' terminals with it; the place
    /// stays and can be used again at once (bento: `cell stop`, everything in the cell; host:
    /// the stew's hc core). Warnings (the host driver says what still runs).
    fn stop(&self, id: &str) -> Result<Vec<String>>;
    /// Takes it off the site, everything in it.
    fn remove(&self, id: &str) -> Result<()>;
    /// The stews the site has (a place of the id: the stew is placed here), each with the
    /// driver's word for its state, in one call, never starting anything; an error means the
    /// site can't be asked. bento: `up`, or `down` while its box is stopped; host: `up`.
    fn stews(&self) -> Result<BTreeMap<String, String>>;
    /// The command line that runs `argv` in the root (for `exec`, and the client's own).
    fn launch(&self, id: &str, argv: &[String], opts: &ExecOpts) -> Result<Launch>;
    /// The command line of an interactive shell in the root.
    fn enter(&self, id: &str) -> Result<Launch>;
    /// Runs `argv` with `stdin` in the root and waits (at most `timeout`). Its exit code is
    /// the command's (bento's own failures, a stopped box with `no_start` among them, come
    /// with codes of their own and are failures like any other).
    fn exec(
        &self,
        id: &str,
        argv: &[String],
        stdin: Option<&[u8]>,
        no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output>;
    /// Runs `argv` in the site's base, outside every stew (bento: in the box's own
    /// namespace), its stdout read by `read` as it comes (`run_stream`, stopped after `idle`
    /// without a byte), and waits. `None`: nothing runs there (with `no_start` a stopped box,
    /// or no box; host: no base dir).
    fn exec_site(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        no_start: bool,
        idle: Option<Duration>,
        read: &mut StdoutReader,
    ) -> Result<Option<(Output, Result<()>)>>;
    /// The dir that holds the stews' roots where they live (bento: `/workspace`).
    fn base(&self) -> String;
    /// A stew's root where it lives (`<base>/<id>`).
    fn root(&self, id: &str) -> Result<String> {
        crate::id::check(id)?;
        Ok(format!("{}/{id}", self.base()))
    }
    /// The TCP ports something listens on in it now, with their URLs, never starting it
    /// (host: none).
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
    run_command(command(launch)?, stdin, timeout)
}

fn command(launch: &Launch) -> Result<Command> {
    let (prog, args) = launch
        .argv
        .split_first()
        .ok_or_else(|| fail!("empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(args).envs(launch.env.iter().map(|(k, v)| (k, v)));
    if let Some(cwd) = &launch.cwd {
        cmd.current_dir(cwd);
    }
    Ok(cmd)
}

/// Sends `sig` to the process group `group`; false when there is none.
fn signal_group(group: libc::pid_t, sig: libc::c_int) -> bool {
    // SAFETY: a plain syscall on a group a child of ours leads
    unsafe { libc::kill(-group, sig) == 0 }
}

/// SIGTERM to the group (a script's trap cleans up), then SIGKILL once it is gone or two
/// seconds later (a grandchild, git under `sh`, would otherwise keep the pipes open);
/// `reap` is called meanwhile, so an exited leader does not count as one still there.
fn stop_group(group: libc::pid_t, mut reap: impl FnMut()) {
    signal_group(group, libc::SIGTERM);
    let grace = Instant::now() + Duration::from_secs(2);
    while Instant::now() < grace {
        reap();
        // signal 0 only checks
        if !signal_group(group, 0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    signal_group(group, libc::SIGKILL);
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
        signal_group(group, libc::SIGKILL);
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
            stop_group(group, || {
                let _ = child.try_wait();
            });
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

/// Runs a launch as `run` does, but hands its stdout to `read` as it comes instead of
/// collecting it (`Output::stdout` stays empty): what it was, and what `read` came to. With
/// `idle`, the group is stopped (as at `run_command`'s timeout) once `read` has waited that
/// long for a byte: a long, steady transfer goes on, a hung one ends. So does the group
/// when `read` fails.
pub fn run_stream<T>(
    launch: &Launch,
    stdin: Option<&[u8]>,
    idle: Option<Duration>,
    read: impl FnOnce(&mut dyn BufRead) -> Result<T>,
) -> Result<(Output, Result<T>)> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;

    let mut cmd = command(launch)?;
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
    let (tx, err) = mpsc::channel();
    let mut pipe = child.stderr.take().expect("piped");
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }

    /// Stdout, noting when a read began (ms since `start`, plus one; 0: not in one).
    struct Waiting<R> {
        pipe: R,
        start: Instant,
        since: Arc<AtomicU64>,
    }
    impl<R: Read> Read for Waiting<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let now = self.start.elapsed().as_millis() as u64 + 1;
            self.since.store(now, Ordering::Relaxed);
            let n = self.pipe.read(buf);
            self.since.store(0, Ordering::Relaxed);
            n
        }
    }
    let start = Instant::now();
    let since = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let stalled = Arc::new(AtomicBool::new(false));
    let watchdog = idle.map(|idle| {
        let (since, done, stalled) = (since.clone(), done.clone(), stalled.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                let at = since.load(Ordering::Relaxed);
                let waited = if at > 0 {
                    start
                        .elapsed()
                        .saturating_sub(Duration::from_millis(at - 1))
                } else {
                    Duration::ZERO
                };
                if waited >= idle {
                    stalled.store(true, Ordering::Relaxed);
                    stop_group(group, || {});
                    return;
                }
                std::thread::sleep((idle - waited).min(Duration::from_millis(100)));
            }
        })
    });
    let mut stdout = BufReader::new(Waiting {
        pipe: child.stdout.take().expect("piped"),
        start,
        since,
    });
    let res = read(&mut stdout);
    // a writer still there gets SIGPIPE
    drop(stdout);
    if res.is_err() {
        stop_group(group, || {
            let _ = child.try_wait();
        });
    }
    let st = child.wait();
    done.store(true, Ordering::Relaxed);
    if let Some(w) = watchdog {
        let _ = w.join();
    }
    let st = st.map_err(|e| fail!("waiting for {prog}: {e}"))?;
    if stalled.load(Ordering::Relaxed) {
        return Err(fail!(
            "{prog} sent nothing for {}s",
            idle.unwrap_or_default().as_secs()
        ));
    }
    // stderr: until EOF, or (a grandchild holding it) a moment more, then the group is killed
    let stderr = err
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_else(|_| {
            signal_group(group, libc::SIGKILL);
            err.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
        });
    let code = st
        .code()
        .or_else(|| st.signal().map(|n| 128 + n))
        .unwrap_or(1);
    let out = Output {
        code,
        stdout: Vec::new(),
        stderr,
    };
    Ok((out, res))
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

    #[test]
    fn streams_stdout() {
        let sh = |s: &str| Launch {
            argv: vec!["sh".into(), "-c".into(), s.into()],
            cwd: None,
            env: vec![],
        };
        // read as it comes: the first line before the command ends
        let t = Instant::now();
        let (out, first) = run_stream(&sh("echo a; sleep 1; echo b >&2"), None, None, |r| {
            let mut line = String::new();
            r.read_line(&mut line)?;
            Ok((line, t.elapsed()))
        })
        .unwrap();
        let (line, at) = first.unwrap();
        assert_eq!((line.as_str(), out.code), ("a\n", 0));
        assert!(at < Duration::from_millis(800), "{at:?}");
        assert_eq!((&out.stdout[..], &out.stderr[..]), (&b""[..], &b"b\n"[..]));
        // more stdin than a pipe holds, and as much back
        let big = vec![b'x'; 1 << 20];
        let (out, n) = run_stream(&sh("cat"), Some(&big), None, |r| {
            let mut all = Vec::new();
            r.read_to_end(&mut all)?;
            Ok(all.len())
        })
        .unwrap();
        assert_eq!((out.code, n.unwrap()), (0, big.len()));
        // a steady trickle outlasts the idle time, silence does not
        let idle = Some(Duration::from_millis(400));
        let (out, n) = run_stream(
            &sh("for i in 1 2 3 4 5 6 7 8; do echo $i; sleep 0.1; done"),
            None,
            idle,
            |r| Ok(r.lines().count()),
        )
        .unwrap();
        assert_eq!((out.code, n.unwrap()), (0, 8));
        let t = Instant::now();
        let hung = run_stream(&sh("echo a; sleep 30"), None, idle, |r| {
            Ok(r.lines().count())
        });
        assert!(hung.is_err());
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        // a failed read stops the command
        let t = Instant::now();
        let (_, res) = run_stream(&sh("yes"), None, None, |r| -> Result<()> {
            let mut line = String::new();
            r.read_line(&mut line)?;
            Err(fail!("enough"))
        })
        .unwrap();
        assert!(res.is_err());
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }
}
