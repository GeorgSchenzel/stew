//! The bento driver, against bento's cells (`CELLS.md`, on top of `contracts.md` v2): a site
//! is one box, each stew a cell of it named by the stew's id, its root `/workspace/<id>`.
//!
//! The box itself is made by hand (`bento create <box>`: its data disk's size is fixed
//! then); a stopped one is booted by `cell create`, `start` and an `exec` without
//! `--no-start`. Unit tests cover its command lines and parsing, against a stand-in bento.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use super::{Driver, ExecOpts, Launch, Output, Port, Status, hc_session, run};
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
    /// The bento binary (`bento` on PATH).
    bin: String,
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
    pub fn new(bin: &str, box_name: &str) -> Self {
        Bento {
            bin: bin.to_string(),
            box_name: box_name.to_string(),
        }
    }

    /// `bento <args>`.
    pub fn argv<S: AsRef<str>>(&self, args: &[S]) -> Vec<String> {
        let mut argv = vec![self.bin.clone()];
        argv.extend(args.iter().map(|a| a.as_ref().to_string()));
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
        };
        let (code, out, err) = run(&launch, None, timeout)?;
        Ok((
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
    }

    /// What bento says for a missing box: stew doesn't make one.
    fn no_box(&self) -> Error {
        fail!(
            "box {b} does not exist: make it with `bento create {b}` (its disk size is fixed then)",
            b = self.box_name
        )
    }

    /// The cell's env: its own hc session. A box has no runtime dir, so hc would put the
    /// session's sockets in its state dir under HOME, where
    /// `<session>/<session>.holder.<n>.sock` passes the 107 bytes a socket path may have
    /// once an id is longer than about 19 characters; `HC_RUNTIME_DIR` keeps them short.
    fn cell_env(&self, id: &str) -> Vec<(String, String)> {
        vec![
            ("HC_SESSION".into(), hc_session(id)),
            ("XDG_RUNTIME_DIR".into(), HC_RUNTIME_DIR.into()),
        ]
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

/// The cells of `bento cell ls <box> --json` and their states (`up`; a stopped box lists
/// none).
pub fn parse_cells(ls_json: &str) -> Result<BTreeMap<String, String>> {
    let cells: Vec<CellJson> =
        serde_json::from_str(ls_json).map_err(|e| fail!("bento cell ls --json: {e}"))?;
    Ok(cells.into_iter().map(|c| (c.name, c.state)).collect())
}

/// `bento cell ports <box> <cell> --json`.
pub fn parse_ports(json: &str) -> Result<Vec<Port>> {
    serde_json::from_str(json).map_err(|e| fail!("bento cell ports --json: {e}"))
}

/// What an exec's exit code means. bento's 121 and 122 can't be told apart from the
/// command's own: they count unless `cell ls` shows the cell up (`up`; an error asking is
/// not up).
pub fn classify(code: i32, no_start: bool, up: impl Fn() -> bool) -> Status {
    match code {
        NO_SUCH | NOT_RUNNING if up() => Status::Exited(code),
        NO_SUCH => Status::NoBox,
        NOT_RUNNING if no_start => Status::NotRunning,
        c => Status::Exited(c),
    }
}

impl Driver for Bento {
    fn create(&self, id: &str) -> Result<String> {
        let root = self.root(id)?;
        let mut args = vec![
            "cell".to_string(),
            "create".into(),
            self.box_name.clone(),
            id.to_string(),
        ];
        for (k, v) in self.cell_env(id) {
            args.push("-e".into());
            args.push(format!("{k}={v}"));
        }
        args.push("--json".into());
        let (code, _, err) = self.bento(&args, None)?;
        match code {
            0 => Ok(root),
            EXISTS => Err(fail!(
                "a cell named {id} already exists in box {}",
                self.box_name
            )),
            NO_SUCH => Err(self.no_box()),
            _ => Err(fail!(
                "bento cell create {} {id}: {} (exit {code})",
                self.box_name,
                message(&err)
            )),
        }
    }

    /// Boots the box (a running one stays as it is), then makes sure the cell is there.
    fn start(&self, id: &str) -> Result<Vec<String>> {
        id::check(id)?;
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
        if !self.stews()?.contains_key(id) {
            return Err(fail!("stew {id} has no cell in box {}", self.box_name));
        }
        Ok(warnings(&err))
    }

    /// Every process in the cell gets SIGHUP, then SIGKILL after 5 s, its dockerd last; a
    /// box that is not running runs nothing of it.
    fn stop(&self, id: &str) -> Result<Vec<String>> {
        id::check(id)?;
        let (code, _, err) = self.bento(&["cell", "stop", &self.box_name, id], None)?;
        match code {
            0 | NOT_RUNNING => Ok(warnings(&err)),
            _ => Err(fail!(
                "bento cell stop {} {id}: {} (exit {code})",
                self.box_name,
                message(&err)
            )),
        }
    }

    /// `--force` always: whether everything is pushed is stew's check, done before, and
    /// what still runs in the cell (its dockerd, dev servers) goes with it.
    fn remove(&self, id: &str) -> Result<()> {
        id::check(id)?;
        let (code, _, err) = self.bento(&["cell", "rm", &self.box_name, id, "--force"], None)?;
        match code {
            0 | NO_SUCH => Ok(()),
            _ => Err(fail!(
                "bento cell rm {} {id}: {} (exit {code})",
                self.box_name,
                message(&err)
            )),
        }
    }

    fn stews(&self) -> Result<BTreeMap<String, String>> {
        let (code, out, err) = self.bento(
            &["cell", "ls", &self.box_name, "--json"],
            Some(Duration::from_secs(20)),
        )?;
        match code {
            0 => parse_cells(&out),
            // no box: none of its cells exists
            NO_SUCH => Ok(BTreeMap::new()),
            _ => Err(fail!("bento cell ls: {} (exit {code})", message(&err))),
        }
    }

    fn launch(&self, id: &str, argv: &[String], opts: &ExecOpts) -> Result<Launch> {
        let root = self.root(id)?;
        if argv.is_empty() {
            return Err(fail!("no command"));
        }
        let mut args = vec![
            "exec".to_string(),
            self.box_name.clone(),
            "--cell".into(),
            id.to_string(),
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
            argv: self.argv(&args),
            cwd: None,
            env: vec![],
        })
    }

    fn enter(&self, id: &str) -> Result<Launch> {
        let root = self.root(id)?;
        Ok(Launch {
            argv: self.argv(&["enter", &self.box_name, "--cell", id, "-w", &root]),
            cwd: None,
            env: vec![],
        })
    }

    fn exec(
        &self,
        id: &str,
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
        let launch = self.launch(id, argv, &opts)?;
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        let up = || {
            self.stews()
                .is_ok_and(|c| c.get(id).is_some_and(|s| s == "up"))
        };
        Ok(Output {
            status: classify(code, no_start, up),
            stdout,
            stderr,
        })
    }

    /// In the box's own namespace, in `/workspace`. Its 121 and 122 are taken as bento's
    /// (nothing stew runs there exits with them).
    fn exec_site(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output> {
        let mut args = vec!["exec".to_string(), self.box_name.clone()];
        if no_start {
            args.push("--no-start".into());
        }
        if stdin.is_some() {
            args.push("-i".into());
        }
        args.extend(["-w".into(), WORKSPACE.into(), "--".into()]);
        args.extend(argv.iter().cloned());
        let launch = Launch {
            argv: self.argv(&args),
            cwd: None,
            env: vec![],
        };
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        Ok(Output {
            status: classify(code, no_start, || false),
            stdout,
            stderr,
        })
    }

    fn base(&self) -> String {
        WORKSPACE.into()
    }

    /// Never boots the box (bento lists nothing then).
    fn ports(&self, id: &str) -> Result<Vec<Port>> {
        id::check(id)?;
        let (code, out, err) = self.bento(
            &["cell", "ports", &self.box_name, id, "--json"],
            Some(Duration::from_secs(20)),
        )?;
        match code {
            0 => parse_ports(&out),
            _ => Err(fail!("bento cell ports: {} (exit {code})", message(&err))),
        }
    }

    fn sandbox(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;

    const ID: &str = "brisk-otter";

    #[test]
    fn command_lines() {
        let b = Bento::new("bento", "dev");
        let argv = ["sh".to_string(), "-c".into(), "echo 'a b'".into()];
        let l = b
            .launch(
                ID,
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
                ID,
                "--no-start",
                "-i",
                "--",
                "sh",
                "-c",
                "echo 'a b'"
            ]
        );
        assert_eq!(
            b.enter(ID).unwrap().argv,
            [
                "bento",
                "enter",
                "dev",
                "--cell",
                ID,
                "-w",
                "/workspace/brisk-otter"
            ]
        );
        assert_eq!(b.root(ID).unwrap(), "/workspace/brisk-otter");

        // a dir: relative to the stew's root, or absolute; never '..'
        let opts = |cwd: &str| ExecOpts {
            cwd: Some(cwd.into()),
            tty: true,
            ..ExecOpts::default()
        };
        let w = |cwd: &str| {
            b.launch(ID, &argv, &opts(cwd))
                .map(|l| l.argv[5..8].to_vec())
        };
        assert_eq!(
            w("a/b").unwrap(),
            ["-t", "-w", "/workspace/brisk-otter/a/b"]
        );
        assert_eq!(w("/root/.claude").unwrap(), ["-t", "-w", "/root/.claude"]);
        assert!(w("../etc").is_err() && w("").is_err());
        assert!(b.launch("../x", &argv, &ExecOpts::default()).is_err());
        assert!(b.enter("../x").is_err() && b.root("../x").is_err());
    }

    #[test]
    fn parses_ls_and_ports() {
        let ls = r#"[
            {"name": "a-b", "dir": "/workspace/a-b", "state": "up"},
            {"name": "c-d", "dir": "/workspace/c-d", "state": "odd"}]"#;
        let cells = parse_cells(ls).unwrap();
        assert_eq!(cells["a-b"], "up");
        assert_eq!(cells["c-d"], "odd");
        assert!(parse_cells("[]").unwrap().is_empty());
        assert!(parse_cells("bento: oops").is_err());

        let ports = r#"[
          {"alias": "web", "port": 8080, "repo": "app", "url": "http://web.a-b.stew:7080/"},
          {"alias": null, "port": 5173, "repo": "app", "url": "http://5173.a-b.stew:7080/"}]"#;
        assert_eq!(
            parse_ports(ports).unwrap(),
            [
                Port {
                    alias: Some("web".into()),
                    port: 8080,
                    repo: Some("app".into()),
                    url: "http://web.a-b.stew:7080/".into()
                },
                Port {
                    alias: None,
                    port: 5173,
                    repo: Some("app".into()),
                    url: "http://5173.a-b.stew:7080/".into()
                }
            ]
        );
        assert!(parse_ports("{}").is_err());
    }

    #[test]
    fn exit_codes_confirmed_by_ls() {
        assert_eq!(classify(0, false, || true), Status::Exited(0));
        // a stopped box lists no cells: its 122 is bento's
        assert_eq!(classify(122, true, || false), Status::NotRunning);
        // the command itself exited 122 in a cell that is up
        assert_eq!(classify(122, true, || true), Status::Exited(122));
        assert_eq!(classify(121, false, || false), Status::NoBox);
        assert_eq!(classify(121, false, || true), Status::Exited(121));
        assert_eq!(classify(122, false, || false), Status::Exited(122));
    }

    #[test]
    fn warnings_from_stderr() {
        assert_eq!(
            warnings("bento: warning: disk 90% full\nbento: other\n"),
            ["bento: disk 90% full"]
        );
    }

    /// Writes an executable script through a child process, so no fd of this process (which
    /// another test thread's fork could inherit) holds it open for writing when it runs.
    pub fn script(path: &Path, text: &str) {
        let tmp = path.with_extension("txt");
        fs::write(&tmp, text).unwrap();
        let ok = std::process::Command::new("install")
            .args(["-m", "755"])
            .arg(&tmp)
            .arg(path)
            .status()
            .unwrap();
        assert!(ok.success());
    }

    /// A stand-in bento: it logs each call's words as a line, and answers `cell <sub>` (or
    /// `<cmd>`) from the files `<key>.out`, `<key>.err` and `<key>.code` in its dir.
    struct Fake {
        dir: tempfile::TempDir,
    }

    impl Fake {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            script(
                &dir.path().join("bento"),
                r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$*" >>"$d/log"
case $1 in cell) k=cell-$2 ;; *) k=$1 ;; esac
[ -f "$d/$k.out" ] && cat "$d/$k.out"
[ -f "$d/$k.err" ] && cat "$d/$k.err" >&2
exit "$(cat "$d/$k.code" 2>/dev/null || echo 0)"
"#,
            );
            Fake { dir }
        }

        fn path(&self) -> PathBuf {
            self.dir.path().to_path_buf()
        }

        fn bento(&self) -> Bento {
            Bento::new(self.path().join("bento").to_str().unwrap(), "dev")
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
        format!(r#"[{{"name": "{ID}", "dir": "/workspace/{ID}", "state": "{state}"}}]"#)
    }

    #[test]
    fn against_a_stand_in() {
        let f = Fake::new();
        let b = f.bento();

        // create: a cell of the site's box with its own hc session
        assert_eq!(b.create(ID).unwrap(), format!("/workspace/{ID}"));
        assert_eq!(
            f.calls(),
            [format!(
                "cell create dev {ID} -e HC_SESSION=stew-{ID} -e XDG_RUNTIME_DIR=/var/run/hc --json"
            )]
        );
        f.answer("cell-create", 123, "", "bento: cell exists\n");
        let e = b.create(ID).unwrap_err().to_string();
        assert!(e.contains("already exists in box dev"), "{e}");
        // no box: stew doesn't make one, it says how
        f.answer("cell-create", 121, "", "bento: no such box dev\n");
        let e = b.create(ID).unwrap_err().to_string();
        assert!(e.contains("`bento create dev`"), "{e}");
        f.answer("cell-create", 125, "", "bento: disk full\n");
        let e = b.create(ID).unwrap_err().to_string();
        assert!(e.contains("disk full (exit 125)"), "{e}");
        f.calls();

        // the site's stews: one `cell ls`, never booting the box
        f.answer("cell-ls", 0, &ls_with("up"), "");
        assert_eq!(b.stews().unwrap()[ID], "up");
        assert_eq!(f.calls(), ["cell ls dev --json"]);
        f.answer("cell-ls", 121, "", "bento: no such box dev\n");
        assert!(b.stews().unwrap().is_empty());
        f.answer("cell-ls", 125, "", "bento: broken\n");
        assert!(b.stews().is_err());

        // start: the box, then the cell must be there
        f.calls();
        f.answer("cell-ls", 0, &ls_with("up"), "");
        f.answer("start", 0, "{}", "bento: warning: something\n");
        assert_eq!(b.start(ID).unwrap(), ["bento: something"]);
        assert_eq!(f.calls(), ["start dev --json", "cell ls dev --json"]);
        f.answer("cell-ls", 0, "[]", "");
        let e = b.start(ID).unwrap_err().to_string();
        assert!(e.contains("no cell in box dev"), "{e}");
        f.answer("start", 121, "", "bento: no such box dev\n");
        assert!(
            b.start(ID)
                .unwrap_err()
                .to_string()
                .contains("bento create dev")
        );

        // remove: always --force (stew checked what is pushed); gone already is fine
        f.calls();
        b.remove(ID).unwrap();
        assert_eq!(f.calls(), [format!("cell rm dev {ID} --force")]);
        f.answer("cell-rm", 121, "", "bento: no such cell\n");
        b.remove(ID).unwrap();
        f.answer("cell-rm", 125, "", "bento: busy\n");
        assert!(b.remove(ID).is_err());

        // exec: in the cell, a dir under its root; 121/122 count unless ls shows it up
        f.calls();
        f.answer("exec", 0, "out", "");
        let out = b
            .exec(ID, &["true".into()], Some(b"in"), Some("notes"), true, None)
            .unwrap();
        assert!(out.ok() && out.stdout() == "out");
        assert_eq!(
            f.calls(),
            [format!(
                "exec dev --cell {ID} --no-start -i -w /workspace/{ID}/notes -- true"
            )]
        );
        f.answer("exec", 122, "", "bento: dev is not running\n");
        f.answer("cell-ls", 0, "[]", "");
        let status = |no_start| {
            b.exec(ID, &["true".into()], None, None, no_start, None)
                .unwrap()
                .status
        };
        assert_eq!(status(true), Status::NotRunning);
        assert_eq!(
            f.calls(),
            [
                format!("exec dev --cell {ID} --no-start -- true"),
                "cell ls dev --json".into()
            ]
        );
        f.answer("cell-ls", 0, &ls_with("up"), "");
        assert_eq!(status(true), Status::Exited(122));
        f.answer("exec", 121, "", "bento: no such cell\n");
        f.answer("cell-ls", 0, "[]", "");
        assert_eq!(status(false), Status::NoBox);
        f.answer("exec", 3, "", "");
        assert_eq!(status(false), Status::Exited(3));

        // the site's own exec: in the box, outside every cell
        f.calls();
        f.answer("exec", 0, "", "");
        assert!(
            b.exec_site(&["true".into()], None, true, None)
                .unwrap()
                .ok()
        );
        assert_eq!(f.calls(), ["exec dev --no-start -w /workspace -- true"]);
        f.answer("exec", 122, "", "bento: dev is not running\n");
        assert_eq!(
            b.exec_site(&["true".into()], None, true, None)
                .unwrap()
                .status,
            Status::NotRunning
        );

        // ports: the cell's URLs
        f.calls();
        f.answer(
            "cell-ports",
            0,
            r#"[{"alias": "web", "port": 8080, "repo": "app", "url": "http://web.brisk-otter.stew:7080/"}]"#,
            "",
        );
        assert_eq!(b.ports(ID).unwrap()[0].port, 8080);
        assert_eq!(f.calls(), [format!("cell ports dev {ID} --json")]);
        f.answer("cell-ports", 121, "", "bento: no such cell\n");
        assert!(b.ports(ID).is_err());
    }
}
