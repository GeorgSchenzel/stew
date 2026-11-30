//! The bento driver, against bento's cells (its CLI as bento's README has it): a site is
//! one box, each stew a cell of it named by the stew's id, its root `/workspace/<id>`.
//!
//! The site names its box, so stew makes it when a stew is placed there and bento says it
//! does not exist (`bento create <box>`, its data disk's size from bento's config); nothing
//! else makes one. A stopped one is booted by `cell create`, `start` and an `exec` without
//! `--no-start`. Unit tests cover its command lines and parsing, against a stand-in bento.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use super::{Driver, ExecOpts, Launch, Output, Port, StdoutReader, hc_session, run, run_stream};
use crate::daemon::progress;
use crate::error::{Error, Result, fail};
use crate::id;

/// Where the box keeps its cells' dirs.
pub const WORKSPACE: &str = "/workspace";

/// The cells' runtime dir (`XDG_RUNTIME_DIR`), where hc puts its sockets: short, and on the
/// box's `/var/run` tmpfs, so it is fresh at every boot.
pub const HC_RUNTIME_DIR: &str = "/var/run/hc";

// bento's exit codes (its README)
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

    /// What bento says for a missing box where stew doesn't make one.
    fn no_box(&self) -> Error {
        fail!(
            "box {b} does not exist: make it with `bento create {b}` (its disk size is fixed then)",
            b = self.box_name
        )
    }

    /// Makes the site's box (it boots too). No timeout: the first box downloads about 1 GB
    /// and builds its tools. One made meanwhile is fine.
    fn create_box(&self) -> Result<()> {
        progress(&format!(
            "box {} does not exist: creating it (the first time takes a few minutes: it \
             downloads about 1 GB and builds the box's tools)",
            self.box_name
        ));
        let (code, _, err) = self.bento(&["create", &self.box_name], None)?;
        match code {
            0 | EXISTS => Ok(()),
            _ => Err(fail!(
                "bento create {}: {} (exit {code})",
                self.box_name,
                message(&err)
            )),
        }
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

/// The cells of `bento cell ls <box> --json` and their states (`up`; `down` while the box
/// is stopped: bento lists them then too, never booting it).
pub fn parse_cells(ls_json: &str) -> Result<BTreeMap<String, String>> {
    let cells: Vec<CellJson> =
        serde_json::from_str(ls_json).map_err(|e| fail!("bento cell ls --json: {e}"))?;
    Ok(cells.into_iter().map(|c| (c.name, c.state)).collect())
}

/// `bento cell ports <box> <cell> --json`.
pub fn parse_ports(json: &str) -> Result<Vec<Port>> {
    serde_json::from_str(json).map_err(|e| fail!("bento cell ports --json: {e}"))
}

impl Driver for Bento {
    /// A missing box is made first (the site names it): only here, where a stew is placed.
    fn create(&self, id: &str, env: &[(String, String)]) -> Result<()> {
        id::check(id)?;
        let mut args = vec![
            "cell".to_string(),
            "create".into(),
            self.box_name.clone(),
            id.to_string(),
        ];
        for (k, v) in self.cell_env(id).into_iter().chain(env.iter().cloned()) {
            args.push("-e".into());
            args.push(format!("{k}={v}"));
        }
        let (mut code, _, mut err) = self.bento(&args, None)?;
        if code == NO_SUCH {
            self.create_box()?;
            (code, _, err) = self.bento(&args, None)?;
        }
        match code {
            0 => Ok(()),
            EXISTS => Err(fail!("box {} has a cell {id} already", self.box_name)),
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
        let (code, _, err) = self.bento(&["start", &self.box_name], None)?;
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

    /// Every process in the cell gets SIGHUP, then SIGKILL after 5 s, its dockerd last (on a
    /// stopped box there is nothing to stop: bento says 0).
    fn stop(&self, id: &str) -> Result<Vec<String>> {
        id::check(id)?;
        let (code, _, err) = self.bento(&["cell", "stop", &self.box_name, id], None)?;
        match code {
            0 => Ok(warnings(&err)),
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
        id::check(id)?;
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
        no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output> {
        let opts = ExecOpts {
            no_start,
            tty: false,
            stdin: stdin.is_some(),
        };
        let launch = self.launch(id, argv, &opts)?;
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        Ok(Output {
            code,
            stdout,
            stderr,
        })
    }

    /// In the box's own namespace, in `/workspace`. Its 121 (no box) and, with `no_start`,
    /// 122 (not running) are taken as bento's: nothing stew runs there exits with them.
    fn exec_site(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        no_start: bool,
        idle: Option<Duration>,
        read: &mut StdoutReader,
    ) -> Result<Option<(Output, Result<()>)>> {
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
        let (out, read) = run_stream(&launch, stdin, idle, read)?;
        if out.code == NO_SUCH || (out.code == NOT_RUNNING && no_start) {
            return Ok(None);
        }
        Ok(Some((out, read)))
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
        assert!(b.launch("../x", &argv, &ExecOpts::default()).is_err());
        assert!(b.enter("../x").is_err() && b.root("../x").is_err());
    }

    #[test]
    fn parses_ls_and_ports() {
        let ls = r#"[
            {"name": "a-b", "dir": "/workspace/a-b", "state": "up"},
            {"name": "c-d", "dir": "/workspace/c-d", "state": "down"}]"#;
        let cells = parse_cells(ls).unwrap();
        assert_eq!(cells["a-b"], "up");
        assert_eq!(cells["c-d"], "down");
        assert!(parse_cells("[]").unwrap().is_empty());
        assert!(parse_cells("bento: oops").is_err());

        let ports = r#"[
          {"port": 8080, "url": "http://8080.a-b.stew:7080/"},
          {"port": 5173, "url": "http://5173.a-b.stew:7080/"}]"#;
        assert_eq!(
            parse_ports(ports).unwrap(),
            [
                Port {
                    port: 8080,
                    url: "http://8080.a-b.stew:7080/".into()
                },
                Port {
                    port: 5173,
                    url: "http://5173.a-b.stew:7080/".into()
                }
            ]
        );
        assert!(parse_ports("{}").is_err());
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
        b.create(ID, &[]).unwrap();
        assert_eq!(
            f.calls(),
            [format!(
                "cell create dev {ID} -e HC_SESSION=stew-{ID} -e XDG_RUNTIME_DIR=/var/run/hc"
            )]
        );
        // a place's own env after the cell's
        let w = Fake::new();
        w.bento()
            .create(ID, &[("CLAUDE_ACCOUNT".into(), "work".into())])
            .unwrap();
        assert_eq!(
            w.calls(),
            [format!(
                "cell create dev {ID} -e HC_SESSION=stew-{ID} -e XDG_RUNTIME_DIR=/var/run/hc -e CLAUDE_ACCOUNT=work"
            )]
        );
        f.answer("cell-create", 123, "", "bento: cell exists\n");
        assert!(b.create(ID, &[]).is_err(), "there already");
        f.calls();
        // no box: the site's is made (one made meanwhile is fine), then the cell; bento
        // still saying no box after that is an error
        f.answer("cell-create", 121, "", "bento: no such box dev\n");
        let cell =
            format!("cell create dev {ID} -e HC_SESSION=stew-{ID} -e XDG_RUNTIME_DIR=/var/run/hc");
        for made in [0, 123] {
            f.answer("create", made, "", "");
            let e = b.create(ID, &[]).unwrap_err().to_string();
            assert!(e.contains("box dev does not exist"), "{e}");
            assert_eq!(f.calls(), [cell.as_str(), "create dev", cell.as_str()]);
        }
        f.answer("create", 125, "", "bento: no space for the disk\n");
        let e = b.create(ID, &[]).unwrap_err().to_string();
        assert!(
            e.contains("bento create dev: bento: no space for the disk (exit 125)"),
            "{e}"
        );
        assert_eq!(f.calls(), [cell.as_str(), "create dev"]);
        f.answer("cell-create", 125, "", "bento: disk full\n");
        let e = b.create(ID, &[]).unwrap_err().to_string();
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
        f.answer("start", 0, "", "bento: warning: something\n");
        assert_eq!(b.start(ID).unwrap(), ["bento: something"]);
        assert_eq!(f.calls(), ["start dev", "cell ls dev --json"]);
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

        // exec: in the cell; its exit code as it is, never a second call
        f.calls();
        f.answer("exec", 0, "out", "");
        let out = b
            .exec(ID, &["true".into()], Some(b"in"), true, None)
            .unwrap();
        assert!(out.ok() && out.stdout() == "out");
        assert_eq!(
            f.calls(),
            [format!("exec dev --cell {ID} --no-start -i -- true")]
        );
        let code = |no_start| {
            b.exec(ID, &["true".into()], None, no_start, None)
                .unwrap()
                .code
        };
        f.answer("exec", 122, "", "bento: dev is not running\n");
        assert_eq!(code(true), 122);
        assert_eq!(
            f.calls(),
            [format!("exec dev --cell {ID} --no-start -- true")]
        );
        f.answer("exec", 3, "", "");
        assert_eq!(code(false), 3);

        // the site's own exec: in the box, outside every cell; a stopped box (with
        // --no-start) or none runs nothing
        f.calls();
        f.answer("exec", 0, "", "");
        let site = |no_start| {
            b.exec_site(&["true".into()], None, no_start, None, &mut |_| Ok(()))
                .unwrap()
                .map(|(o, _)| o.code)
        };
        assert_eq!(site(true), Some(0));
        assert_eq!(f.calls(), ["exec dev --no-start -w /workspace -- true"]);
        f.answer("exec", 122, "", "bento: dev is not running\n");
        assert_eq!(site(true), None);
        assert_eq!(site(false), Some(122));
        f.answer("exec", 121, "", "bento: no such box dev\n");
        assert_eq!(site(false), None);

        // a stopped box's cell stops as a running one's: 0; anything else fails
        f.calls();
        b.stop(ID).unwrap();
        assert_eq!(f.calls(), [format!("cell stop dev {ID}")]);
        f.answer("cell-stop", 122, "", "bento: dev is not running\n");
        assert!(b.stop(ID).is_err());

        // ports: the cell's URLs
        f.calls();
        f.answer(
            "cell-ports",
            0,
            r#"[{"port": 8080, "url": "http://8080.brisk-otter.stew:7080/"}]"#,
            "",
        );
        assert_eq!(b.ports(ID).unwrap()[0].port, 8080);
        assert_eq!(f.calls(), [format!("cell ports dev {ID} --json")]);
        f.answer("cell-ports", 121, "", "bento: no such cell\n");
        assert!(b.ports(ID).is_err());
    }
}
