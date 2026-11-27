//! The bento driver, against bento's cells (`CELLS.md`, on top of `contracts.md` v2): a site
//! is one box, each stew a cell of it named by the stew's id, its root `/workspace/<id>`.
//! Reached with `bento …`, or `<via> bento …` (e.g. `ssh mac`), whose arguments are then
//! shell-quoted (ssh joins them into one line).
//!
//! The box itself is made by hand (`bento create <box>`: its data disk's size is fixed
//! then); a stopped one is booted by `cell create`, `start` and an `exec` without
//! `--no-start`. Stopping a stew stops its cell, never the box. Unit tests cover its
//! command lines and parsing, against a stand-in bento.

use std::time::Duration;

use serde::Deserialize;

use super::{
    BoxState, Driver, ExecOpts, Launch, LocalRemotes, Output, Port, Status, Target, hc_session,
    run, shell_quote,
};
use crate::config::DriverKind;
use crate::error::{Error, Result, fail};
use crate::id;

/// Where the box keeps its cells' dirs.
pub const WORKSPACE: &str = "/workspace";

/// The cells' runtime dir (`XDG_RUNTIME_DIR`), where hc puts its sockets: short, and on the
/// box's `/var/run` tmpfs, so it is fresh at every boot.
pub const HC_RUNTIME_DIR: &str = "/var/run/hc";

// bento's exit codes (contracts.md, Exit codes; CELLS.md)
const NO_SUCH: i32 = 121;
const NOT_RUNNING: i32 = 122;
const EXISTS: i32 = 123;

pub struct Bento {
    via: Vec<String>,
    /// The box every stew of the site is a cell of.
    box_name: String,
}

/// A line of `bento cell ls <box> --json`.
#[derive(Deserialize)]
struct CellJson {
    name: String,
    state: String,
}

impl Bento {
    pub fn new(via: Option<&str>, box_name: &str) -> Self {
        Bento {
            via: via
                .map(|v| v.split_whitespace().map(String::from).collect())
                .unwrap_or_default(),
            box_name: box_name.to_string(),
        }
    }

    /// `bento <args>`, behind `via` when set.
    pub fn argv<S: AsRef<str>>(&self, args: &[S]) -> Vec<String> {
        self.argv_tty(args, false)
    }

    /// As `argv`; with `tty`, an ssh `via` asks for a remote pty (`ssh -t`), or the bento
    /// there has no TTY for `enter` and `exec -t`.
    fn argv_tty<S: AsRef<str>>(&self, args: &[S], tty: bool) -> Vec<String> {
        let mut argv = self.via.clone();
        if tty
            && argv
                .first()
                .is_some_and(|p| p.rsplit('/').next() == Some("ssh"))
        {
            argv.insert(1, "-t".into());
        }
        let quote = !self.via.is_empty();
        argv.push("bento".into());
        argv.extend(args.iter().map(|a| {
            if quote {
                shell_quote(a.as_ref())
            } else {
                a.as_ref().to_string()
            }
        }));
        argv
    }

    fn bento<S: AsRef<str>>(
        &self,
        args: &[S],
        timeout: Option<Duration>,
    ) -> Result<(i32, String, String)> {
        let launch = Launch {
            argv: self.argv(args),
            cwd: None,
            env: vec![],
            path: vec![],
        };
        let (code, out, err) = run(&launch, None, timeout)?;
        Ok((
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
    }

    /// The stew's root in the box.
    fn root_of(&self, t: &Target) -> Result<String> {
        id::check(&t.id)?;
        Ok(format!("{WORKSPACE}/{}", t.id))
    }

    /// What `cell create` refuses for a missing box: bento says so, stew doesn't make one.
    fn no_box(&self) -> Error {
        fail!(
            "box {b} does not exist: make it with `bento create {b}` (its disk size is fixed then)",
            b = self.box_name
        )
    }

    /// The cell's env: the stew's, and its own hc session. A box has no runtime dir, so hc
    /// would put the session's sockets in its state dir under HOME, where
    /// `<session>/<session>.holder.<n>.sock` passes the 107 bytes a socket path may have
    /// once an id is longer than about 19 characters; `HC_RUNTIME_DIR` keeps them short.
    fn cell_env(&self, t: &Target) -> Vec<(String, String)> {
        let mut env = t.env.clone();
        env.push(("HC_SESSION".into(), hc_session(&t.id)));
        env.push(("XDG_RUNTIME_DIR".into(), HC_RUNTIME_DIR.into()));
        env
    }
}

/// bento's `bento: warning: …` lines.
fn warnings(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix("bento: warning: "))
        .map(|w| format!("bento: {w}"))
        .collect()
}

fn message(stderr: &str) -> String {
    let m = stderr.trim();
    if m.is_empty() {
        "failed".into()
    } else {
        m.replace('\n', "; ")
    }
}

/// A cell's state from `bento cell ls <box> --json`: `up` is running, `down` (its box is
/// not running) stopped.
pub fn parse_state(ls_json: &str, name: &str) -> Result<BoxState> {
    let cells: Vec<CellJson> =
        serde_json::from_str(ls_json).map_err(|e| fail!("bento cell ls --json: {e}"))?;
    Ok(match cells.into_iter().find(|c| c.name == name) {
        None => BoxState::Missing,
        Some(c) => match c.state.as_str() {
            "up" => BoxState::Running,
            "down" => BoxState::Stopped,
            other => BoxState::Other(other.to_string()),
        },
    })
}

/// `bento cell ports <box> <cell> --json`.
pub fn parse_ports(json: &str) -> Result<Vec<Port>> {
    serde_json::from_str(json).map_err(|e| fail!("bento cell ports --json: {e}"))
}

/// What an exec's exit code means. bento's 121 and 122 can't be told apart from the
/// command's own, so they count only when `cell ls --json` confirms them (`state`).
pub fn classify(code: i32, no_start: bool, state: impl FnOnce() -> Result<BoxState>) -> Status {
    match code {
        NO_SUCH | NOT_RUNNING => match state() {
            Ok(BoxState::Missing) => Status::NoBox,
            Ok(BoxState::Running) => Status::Exited(code),
            Ok(_) if code == NOT_RUNNING && no_start => Status::NotRunning,
            _ => Status::Exited(code),
        },
        c => Status::Exited(c),
    }
}

impl Driver for Bento {
    fn kind(&self) -> DriverKind {
        DriverKind::Bento
    }

    fn create(&self, t: &Target) -> Result<String> {
        let root = self.root_of(t)?;
        let mut args = vec![
            "cell".to_string(),
            "create".into(),
            self.box_name.clone(),
            t.id.clone(),
        ];
        for (k, v) in self.cell_env(t) {
            args.push("-e".into());
            args.push(format!("{k}={v}"));
        }
        args.push("--json".into());
        let (code, _, err) = self.bento(&args, None)?;
        match code {
            0 => Ok(root),
            EXISTS => Err(fail!(
                "a cell named {} already exists in box {}",
                t.id,
                self.box_name
            )),
            NO_SUCH => Err(self.no_box()),
            _ => Err(fail!(
                "bento cell create {} {}: {} (exit {code})",
                self.box_name,
                t.id,
                message(&err)
            )),
        }
    }

    /// Boots the box (a running one stays as it is), then makes sure the cell is there.
    fn start(&self, t: &Target) -> Result<Vec<String>> {
        id::check(&t.id)?;
        let (code, _, err) = self.bento(&["start", &self.box_name, "--json"], None)?;
        match code {
            0 => {}
            NO_SUCH => return Err(self.no_box()),
            _ => {
                return Err(fail!(
                    "bento start {}: {} (exit {code})",
                    self.box_name,
                    message(&err)
                ));
            }
        }
        if self.state(t)? == BoxState::Missing {
            return Err(fail!("stew {} has no cell in box {}", t.id, self.box_name));
        }
        Ok(warnings(&err))
    }

    /// Stops what runs in the cell; the box and the other cells keep running.
    fn stop(&self, t: &Target) -> Result<Vec<String>> {
        id::check(&t.id)?;
        let (code, _, err) = self.bento(&["cell", "stop", &self.box_name, &t.id], None)?;
        match code {
            // a box that is not running runs nothing of the cell
            0 | NOT_RUNNING => Ok(warnings(&err)),
            _ => Err(fail!(
                "bento cell stop {} {}: {} (exit {code})",
                self.box_name,
                t.id,
                message(&err)
            )),
        }
    }

    /// `--force` always: whether everything is pushed is stew's check, done before, and
    /// what still runs in the cell (its dockerd, dev servers) goes with it.
    fn remove(&self, t: &Target, _force: bool) -> Result<()> {
        id::check(&t.id)?;
        let (code, _, err) = self.bento(&["cell", "rm", &self.box_name, &t.id, "--force"], None)?;
        match code {
            0 | NO_SUCH => Ok(()),
            _ => Err(fail!(
                "bento cell rm {} {}: {} (exit {code})",
                self.box_name,
                t.id,
                message(&err)
            )),
        }
    }

    fn state(&self, t: &Target) -> Result<BoxState> {
        let (code, out, err) = self.bento(
            &["cell", "ls", &self.box_name, "--json"],
            Some(Duration::from_secs(20)),
        )?;
        match code {
            0 => parse_state(&out, &t.id),
            // no box: none of its cells exists
            NO_SUCH => Ok(BoxState::Missing),
            _ => Err(fail!("bento cell ls: {} (exit {code})", message(&err))),
        }
    }

    fn launch(&self, t: &Target, argv: &[String], opts: &ExecOpts) -> Result<Launch> {
        let root = self.root_of(t)?;
        if argv.is_empty() {
            return Err(fail!("no command"));
        }
        let mut args = vec![
            "exec".to_string(),
            self.box_name.clone(),
            "--cell".into(),
            t.id.clone(),
        ];
        if opts.no_start {
            args.push("--no-start".into());
        }
        if opts.stdin {
            args.push("-i".into());
        }
        if opts.tty {
            args.push("-t".into());
        }
        if let Some(cwd) = &opts.cwd {
            super::check_cwd(cwd)?;
            args.push("-w".into());
            args.push(if cwd.starts_with('/') {
                cwd.clone()
            } else {
                format!("{root}/{cwd}")
            });
        }
        args.push("--".into());
        args.extend(argv.iter().cloned());
        Ok(Launch {
            argv: self.argv_tty(&args, opts.tty),
            cwd: None,
            env: vec![],
            path: vec![],
        })
    }

    fn enter(&self, t: &Target) -> Result<Launch> {
        let root = self.root_of(t)?;
        Ok(Launch {
            argv: self.argv_tty(
                &["enter", &self.box_name, "--cell", &t.id, "-w", &root],
                true,
            ),
            cwd: None,
            env: vec![],
            path: vec![],
        })
    }

    fn exec(
        &self,
        t: &Target,
        argv: &[String],
        stdin: Option<&[u8]>,
        cwd: Option<&str>,
        no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output> {
        let opts = ExecOpts {
            no_start,
            tty: false,
            stdin: stdin.is_some(),
            cwd: cwd.map(String::from),
        };
        let launch = self.launch(t, argv, &opts)?;
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        Ok(Output {
            status: classify(code, no_start, || self.state(t)),
            stdout,
            stderr,
        })
    }

    /// Never boots the box (bento lists nothing then).
    fn ports(&self, t: &Target) -> Result<Vec<Port>> {
        id::check(&t.id)?;
        let (code, out, err) = self.bento(
            &["cell", "ports", &self.box_name, &t.id, "--json"],
            Some(Duration::from_secs(20)),
        )?;
        match code {
            0 => parse_ports(&out),
            _ => Err(fail!("bento cell ports: {} (exit {code})", message(&err))),
        }
    }

    fn root(&self, t: &Target) -> Result<String> {
        self.root_of(t)
    }

    fn local_remotes(&self) -> LocalRemotes {
        LocalRemotes::None
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn target() -> Target {
        Target {
            id: "port-forwarding-k3fq".into(),
            env: vec![("STEW_TOKEN".into(), "t0k".into())],
        }
    }

    #[test]
    fn command_lines() {
        let b = Bento::new(None, "dev");
        let t = target();
        let argv = ["sh".to_string(), "-c".into(), "echo 'a b'".into()];
        let l = b
            .launch(
                &t,
                &argv,
                &ExecOpts {
                    no_start: true,
                    tty: false,
                    stdin: true,
                    cwd: None,
                },
            )
            .unwrap();
        assert_eq!(
            l.argv,
            [
                "bento",
                "exec",
                "dev",
                "--cell",
                "port-forwarding-k3fq",
                "--no-start",
                "-i",
                "--",
                "sh",
                "-c",
                "echo 'a b'"
            ]
        );
        assert_eq!(
            b.enter(&t).unwrap().argv,
            [
                "bento",
                "enter",
                "dev",
                "--cell",
                "port-forwarding-k3fq",
                "-w",
                "/workspace/port-forwarding-k3fq"
            ]
        );
        assert_eq!(b.root(&t).unwrap(), "/workspace/port-forwarding-k3fq");

        // a dir: relative to the stew's root, or absolute; never '..'
        let opts = |cwd: &str| ExecOpts {
            cwd: Some(cwd.into()),
            tty: true,
            ..ExecOpts::default()
        };
        let w = |cwd: &str| {
            b.launch(&t, &argv, &opts(cwd))
                .map(|l| l.argv[5..8].to_vec())
        };
        assert_eq!(
            w("a/b").unwrap(),
            ["-t", "-w", "/workspace/port-forwarding-k3fq/a/b"]
        );
        assert_eq!(w("/root/.claude").unwrap(), ["-t", "-w", "/root/.claude"]);
        assert!(w("../etc").is_err() && w("").is_err());

        // behind ssh, everything after `via` is one shell line's words
        let b = Bento::new(Some("ssh  mac"), "dev");
        let l = b.launch(&t, &argv, &ExecOpts::default()).unwrap();
        assert_eq!(
            l.argv,
            [
                "ssh",
                "mac",
                "bento",
                "exec",
                "dev",
                "--cell",
                "port-forwarding-k3fq",
                "--",
                "sh",
                "-c",
                "'echo '\\''a b'\\'''"
            ]
        );
        // and the TTY commands get a remote pty
        assert_eq!(b.enter(&t).unwrap().argv[..3], ["ssh", "-t", "mac"]);
        let tty = ExecOpts {
            tty: true,
            ..ExecOpts::default()
        };
        assert_eq!(
            b.launch(&t, &argv, &tty).unwrap().argv[..3],
            ["ssh", "-t", "mac"]
        );
        let bad = Target {
            id: "../x".into(),
            env: vec![],
        };
        assert!(b.launch(&bad, &argv, &ExecOpts::default()).is_err());
        assert!(b.enter(&bad).is_err() && b.root(&bad).is_err());
    }

    #[test]
    fn parses_ls_and_ports() {
        let ls = r#"[
            {"name": "a-k3fq", "dir": "/workspace/a-k3fq", "state": "up"},
            {"name": "b-k3fq", "dir": "/workspace/b-k3fq", "state": "down"},
            {"name": "c-k3fq", "dir": "/workspace/c-k3fq", "state": "odd"}]"#;
        assert_eq!(parse_state(ls, "a-k3fq").unwrap(), BoxState::Running);
        assert_eq!(parse_state(ls, "b-k3fq").unwrap(), BoxState::Stopped);
        assert_eq!(
            parse_state(ls, "c-k3fq").unwrap(),
            BoxState::Other("odd".into())
        );
        assert_eq!(parse_state(ls, "d-k3fq").unwrap(), BoxState::Missing);
        assert_eq!(parse_state("[]", "a-k3fq").unwrap(), BoxState::Missing);
        assert!(parse_state("bento: oops", "a").is_err());

        let ports = r#"[
          {"alias": "web", "port": 8080, "repo": "app", "url": "http://web.k3fq.stew:7080/"},
          {"alias": null, "port": 5173, "repo": "app", "url": "http://5173.k3fq.stew:7080/"}]"#;
        assert_eq!(
            parse_ports(ports).unwrap(),
            [
                Port {
                    alias: Some("web".into()),
                    port: 8080,
                    repo: Some("app".into()),
                    url: "http://web.k3fq.stew:7080/".into()
                },
                Port {
                    alias: None,
                    port: 5173,
                    repo: Some("app".into()),
                    url: "http://5173.k3fq.stew:7080/".into()
                }
            ]
        );
        assert!(parse_ports("[]").unwrap().is_empty());
        assert!(parse_ports("{}").is_err());
    }

    #[test]
    fn exit_codes_confirmed_by_ls() {
        let st = |s: BoxState| move || Ok(s);
        assert_eq!(classify(0, false, st(BoxState::Running)), Status::Exited(0));
        assert_eq!(
            classify(122, true, st(BoxState::Stopped)),
            Status::NotRunning
        );
        // the command itself exited 122 in a cell of a running box
        assert_eq!(
            classify(122, true, st(BoxState::Running)),
            Status::Exited(122)
        );
        assert_eq!(classify(121, false, st(BoxState::Missing)), Status::NoBox);
        assert_eq!(
            classify(121, false, st(BoxState::Running)),
            Status::Exited(121)
        );
        assert_eq!(
            classify(122, true, || Err(fail!("unreachable"))),
            Status::Exited(122)
        );
    }

    #[test]
    fn warnings_from_stderr() {
        assert_eq!(
            warnings("bento: warning: disk 90% full\nbento: other\n"),
            ["bento: disk 90% full"]
        );
    }

    /// A stand-in bento, reached as `via`: it logs each call's words (after `bento`) as a
    /// line, and answers `cell <sub>` (or `<cmd>`) from the files `<key>.out`, `<key>.err`
    /// and `<key>.code` in its dir.
    struct Fake {
        dir: tempfile::TempDir,
    }

    impl Fake {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let script = dir.path().join("fake");
            fs::write(
                &script,
                r#"#!/bin/sh
d=$(dirname "$0")
shift
printf '%s\n' "$*" >>"$d/log"
case $1 in cell) k=cell-$2 ;; *) k=$1 ;; esac
[ -f "$d/$k.out" ] && cat "$d/$k.out"
[ -f "$d/$k.err" ] && cat "$d/$k.err" >&2
exit "$(cat "$d/$k.code" 2>/dev/null || echo 0)"
"#,
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            Fake { dir }
        }

        fn path(&self) -> PathBuf {
            self.dir.path().to_path_buf()
        }

        fn bento(&self) -> Bento {
            Bento::new(Some(self.path().join("fake").to_str().unwrap()), "dev")
        }

        fn answer(&self, key: &str, code: i32, out: &str, err: &str) {
            let p = |ext: &str| self.path().join(format!("{key}.{ext}"));
            fs::write(p("code"), code.to_string()).unwrap();
            fs::write(p("out"), out).unwrap();
            fs::write(p("err"), err).unwrap();
        }

        /// The calls since the last look.
        fn calls(&self) -> Vec<String> {
            let log = self.path().join("log");
            let text = fs::read_to_string(&log).unwrap_or_default();
            let _ = fs::remove_file(&log);
            text.lines().map(String::from).collect()
        }
    }

    fn ls_with(state: &str) -> String {
        format!(
            r#"[{{"name": "port-forwarding-k3fq", "dir": "/workspace/port-forwarding-k3fq", "state": "{state}"}}]"#
        )
    }

    #[test]
    fn against_a_stand_in() {
        let f = Fake::new();
        let b = f.bento();
        let t = target();
        let id = "port-forwarding-k3fq";

        // create: a cell of the site's box, the stew's env and its own hc session
        assert_eq!(b.create(&t).unwrap(), format!("/workspace/{id}"));
        assert_eq!(
            f.calls(),
            [format!(
                "cell create dev {id} -e STEW_TOKEN=t0k -e HC_SESSION=stew-{id} -e XDG_RUNTIME_DIR=/var/run/hc --json"
            )]
        );
        f.answer("cell-create", 123, "", "bento: cell exists\n");
        let e = b.create(&t).unwrap_err().to_string();
        assert!(e.contains("already exists in box dev"), "{e}");
        // no box: stew doesn't make one, it says how
        f.answer("cell-create", 121, "", "bento: no such box dev\n");
        let e = b.create(&t).unwrap_err().to_string();
        assert!(e.contains("`bento create dev`"), "{e}");
        f.answer("cell-create", 125, "", "bento: disk full\n");
        let e = b.create(&t).unwrap_err().to_string();
        assert!(e.contains("disk full (exit 125)"), "{e}");
        f.calls();

        // state: from the box's cells, never booting it
        f.answer("cell-ls", 0, &ls_with("up"), "");
        assert_eq!(b.state(&t).unwrap(), BoxState::Running);
        assert_eq!(f.calls(), ["cell ls dev --json"]);
        f.answer("cell-ls", 0, &ls_with("down"), "");
        assert_eq!(b.state(&t).unwrap(), BoxState::Stopped);
        f.answer("cell-ls", 121, "", "bento: no such box dev\n");
        assert_eq!(b.state(&t).unwrap(), BoxState::Missing);
        f.answer("cell-ls", 125, "", "bento: broken\n");
        assert!(b.state(&t).is_err());

        // start: the box, then the cell must be there
        f.calls();
        f.answer("cell-ls", 0, &ls_with("up"), "");
        f.answer("start", 0, "{}", "bento: warning: something\n");
        assert_eq!(b.start(&t).unwrap(), ["bento: something"]);
        assert_eq!(f.calls(), ["start dev --json", "cell ls dev --json"]);
        f.answer("cell-ls", 0, "[]", "");
        let e = b.start(&t).unwrap_err().to_string();
        assert!(e.contains("no cell in box dev"), "{e}");
        f.answer("start", 121, "", "bento: no such box dev\n");
        assert!(
            b.start(&t)
                .unwrap_err()
                .to_string()
                .contains("bento create dev")
        );

        // stop: the cell, never the box; a box that is not running is fine
        f.calls();
        b.stop(&t).unwrap();
        assert_eq!(f.calls(), [format!("cell stop dev {id}")]);
        f.answer("cell-stop", 122, "", "bento: dev is not running\n");
        b.stop(&t).unwrap();
        f.answer("cell-stop", 121, "", "bento: no such cell\n");
        assert!(b.stop(&t).is_err());

        // remove: always --force (stew checked what is pushed); gone already is fine
        f.calls();
        b.remove(&t, false).unwrap();
        assert_eq!(f.calls(), [format!("cell rm dev {id} --force")]);
        f.answer("cell-rm", 121, "", "bento: no such cell\n");
        b.remove(&t, true).unwrap();
        f.answer("cell-rm", 125, "", "bento: busy\n");
        assert!(b.remove(&t, true).is_err());

        // exec: in the cell, a dir under its root; 121/122 only count when ls agrees
        f.calls();
        f.answer("exec", 0, "out", "");
        let out = b
            .exec(&t, &["true".into()], Some(b"in"), Some("notes"), true, None)
            .unwrap();
        assert!(out.ok() && out.stdout() == "out");
        assert_eq!(
            f.calls(),
            [format!(
                "exec dev --cell {id} --no-start -i -w /workspace/{id}/notes -- true"
            )]
        );
        f.answer("exec", 122, "", "bento: dev is not running\n");
        f.answer("cell-ls", 0, &ls_with("down"), "");
        let status = |no_start| {
            b.exec(&t, &["true".into()], None, None, no_start, None)
                .unwrap()
                .status
        };
        assert_eq!(status(true), Status::NotRunning);
        assert_eq!(
            f.calls(),
            [
                format!("exec dev --cell {id} --no-start -- true"),
                "cell ls dev --json".into()
            ]
        );
        f.answer("cell-ls", 0, &ls_with("up"), "");
        assert_eq!(status(true), Status::Exited(122));
        f.answer("exec", 121, "", "bento: no such cell\n");
        f.answer("cell-ls", 0, "[]", "");
        assert_eq!(status(false), Status::NoBox);
        f.answer("cell-ls", 121, "", "bento: no such box\n");
        assert_eq!(status(false), Status::NoBox);
        f.answer("exec", 3, "", "");
        assert_eq!(status(false), Status::Exited(3));

        // ports: the cell's URLs
        f.calls();
        f.answer(
            "cell-ports",
            0,
            r#"[{"alias": "web", "port": 8080, "repo": "app", "url": "http://web.k3fq.stew:7080/"}]"#,
            "",
        );
        let ports = b.ports(&t).unwrap();
        assert_eq!(ports[0].url, "http://web.k3fq.stew:7080/");
        assert_eq!(f.calls(), [format!("cell ports dev {id} --json")]);
        f.answer("cell-ports", 121, "", "bento: no such cell\n");
        assert!(b.ports(&t).is_err());
    }
}
