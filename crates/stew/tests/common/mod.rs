#![allow(dead_code)]

//! A scratch world for stew's tests: its own HOME, git config, XDG and runtime dirs, a bare
//! notes remote, repos as bare remotes, the daemon in the foreground on its own sockets (the
//! host's and the one of site `b`'s boxes), and the CLI as its client. Nothing of the user's (config, hc cores) is touched.

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

pub struct Env {
    _tmp: TempDir,
    pub base: PathBuf,
    pub home: PathBuf,
}

impl Env {
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(
            base.join("gitconfig"),
            "[user]\nname = T\nemail = t@example.com\n[init]\ndefaultBranch = main\n[protocol \"file\"]\nallow = always\n",
        )
        .unwrap();
        Env {
            _tmp: tmp,
            base,
            home,
        }
    }

    /// A runtime dir of the test's own (short: socket paths).
    pub fn runtime(&self) -> PathBuf {
        let d = self.base.join("xrun");
        fs::create_dir_all(&d).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        d
    }

    /// An isolated environment: this home, this gitconfig, no XDG or stew variables, and
    /// `stew` on PATH (the notes hook runs it).
    pub fn envs(&self, cmd: &mut Command) {
        let stew = Path::new(env!("CARGO_BIN_EXE_stew")).parent().unwrap();
        let own = std::env::var_os("PATH").unwrap_or_default();
        let dirs = [stew.to_path_buf()].into_iter();
        cmd.env(
            "PATH",
            std::env::join_paths(dirs.chain(std::env::split_paths(&own))).unwrap(),
        );
        for var in [
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "XDG_DATA_HOME",
            "STEW_HUB",
            "HC_SESSION",
            "HC_SOCKET",
            "HC_TERMINAL_ID",
            "HC_TERMINAL_SOCKET",
            "CLAUDE_CONFIG_DIR",
        ] {
            cmd.env_remove(var);
        }
        // never the user's runtime dir: hc there would start cores as systemd user units
        cmd.env("XDG_RUNTIME_DIR", self.runtime());
        cmd.env("GIT_CONFIG_GLOBAL", self.base.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.home);
    }

    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(dir).args(args);
        self.envs(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?} in {} failed: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A shell command in `dir`, as an agent in a stew would run it.
    pub fn sh(&self, dir: &Path, script: &str) -> String {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]).current_dir(dir);
        self.envs(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{script}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// A bare remote `<base>/remotes/<name>.git` (`name` may have an owner: `x/app`) with a
    /// commit on each branch and `HEAD` pointing at `head` (which need not exist).
    pub fn remote(&self, name: &str, branches: &[&str], head: &str) -> PathBuf {
        let bare = self.base.join(format!("remotes/{name}.git"));
        let work = self.base.join(format!("work/{name}"));
        fs::create_dir_all(&work).unwrap();
        self.git(
            &self.base,
            &["init", "-q", "--bare", bare.to_str().unwrap()],
        );
        self.git(&work, &["init", "-q"]);
        fs::write(work.join("README"), name).unwrap();
        self.git(&work, &["add", "README"]);
        self.git(&work, &["commit", "-q", "-m", "init"]);
        for b in branches {
            self.git(
                &work,
                &[
                    "push",
                    "-q",
                    bare.to_str().unwrap(),
                    &format!("HEAD:refs/heads/{b}"),
                ],
            );
        }
        self.git(
            &bare,
            &["symbolic-ref", "HEAD", &format!("refs/heads/{head}")],
        );
        bare
    }

    pub fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }
}

/// Every stew of `status --json`'s board, in its order.
pub fn stews(board: &serde_json::Value) -> Vec<&serde_json::Value> {
    let groups = board["groups"].as_array().unwrap().iter();
    groups
        .flat_map(|g| g["stews"].as_array().unwrap())
        .collect()
}

/// Writes an executable script through a child process, so no fd of this process (which a
/// fork in another test thread could inherit) holds it open for writing when it runs
/// (`Text file busy`).
pub fn script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let tmp = path.with_extension("txt");
    fs::write(&tmp, text).unwrap();
    let ok = Command::new("install")
        .args(["-m", "755"])
        .arg(&tmp)
        .arg(path)
        .status()
        .unwrap();
    assert!(ok.success());
}

pub fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A child killed by its PID when dropped.
pub struct Kid(pub Child);

impl Drop for Kid {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// A world with a hub on node `n`: the notes remote, site `t` (the default: host in
/// `<base>/stews`) and `t2` (host in `<base>/stews2`), and the transcripts remote; `extra`
/// is more config.
pub struct World {
    pub env: Env,
    pub notes: PathBuf,
    pub stews: PathBuf,
    pub transcripts: PathBuf,
    pub socket: PathBuf,
    /// The socket of `box_site`'s boxes (what bento's channel would reach).
    pub box_socket: PathBuf,
    /// The site that socket belongs to: `b` (no site unless `extra` has it).
    pub box_site: String,
    /// Dirs put first on the daemon's PATH.
    pub path: Vec<PathBuf>,
    pub daemon: Option<Kid>,
}

impl World {
    pub fn new(extra: &str) -> Self {
        Self::with(|stews| {
            format!(
                "default_site: t\nsites:\n  t: {{driver: host, root: {}}}\n  t2: {{driver: host, root: {}2}}\n{extra}",
                stews.display(),
                stews.display()
            )
        })
    }

    /// A world whose config has no `sites:`.
    pub fn without_sites() -> Self {
        Self::with(|_| String::new())
    }

    /// A world whose config ends with what `rest` makes of the stews' dir.
    fn with(rest: impl FnOnce(&Path) -> String) -> Self {
        let env = Env::new();
        let notes = env.base.join("remotes/notes.git");
        let transcripts = env.base.join("remotes/transcripts.git");
        for r in [&notes, &transcripts] {
            env.git(&env.base, &["init", "-q", "--bare", r.to_str().unwrap()]);
        }
        let stews = env.base.join("stews");
        env.write(
            ".config/stew/config.yaml",
            &format!(
                "artifacts: {}\ntranscripts: {}\nnode: n\n{}",
                notes.display(),
                transcripts.display(),
                rest(&stews)
            ),
        );
        let socket = env.base.join("run/stew.sock");
        let box_socket = env.base.join("run/box.sock");
        let mut w = World {
            env,
            notes,
            stews,
            transcripts,
            socket,
            box_socket,
            box_site: "b".into(),
            path: vec![],
            daemon: None,
        };
        w.start();
        w
    }

    /// (Re)starts the daemon.
    pub fn start(&mut self) {
        self.daemon.take();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_stew"));
        cmd.args(["daemon", "--socket", self.socket.to_str().unwrap()])
            .arg("--box-socket")
            .arg(format!("{}={}", self.box_site, self.box_socket.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.env.envs(&mut cmd);
        cmd.env("PATH", self.path_var());
        self.daemon = Some(Kid(cmd.spawn().unwrap()));
        let (socket, box_socket) = (self.socket.clone(), self.box_socket.clone());
        wait_for("the daemon", 10, || {
            UnixStream::connect(&socket).is_ok() && UnixStream::connect(&box_socket).is_ok()
        });
    }

    /// `path`, then the dir of the stew binary (host stews' processes find `stew` there),
    /// then the test's own PATH.
    pub fn path_var(&self) -> std::ffi::OsString {
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_stew"));
        let own = std::env::var_os("PATH").unwrap_or_default();
        std::env::join_paths(
            self.path
                .iter()
                .cloned()
                .chain([exe.parent().unwrap().to_path_buf()])
                .chain(std::env::split_paths(&own)),
        )
        .unwrap()
    }

    pub fn stew_in(&self, args: &[&str], cwd: &Path) -> Run {
        self.stew_on(&self.socket, args, cwd)
    }

    /// `stew` in `cwd` as a process in a box of `box_site` runs it: on that site's socket.
    pub fn stew_box(&self, args: &[&str], cwd: &Path) -> Run {
        self.stew_on(&self.box_socket, args, cwd)
    }

    fn stew_on(&self, socket: &Path, args: &[&str], cwd: &Path) -> Run {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_stew"));
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.env.envs(&mut cmd);
        cmd.env("STEW_HUB", socket);
        let out = cmd.output().unwrap();
        Run {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    pub fn stew(&self, args: &[&str]) -> Run {
        self.stew_in(args, &self.env.base)
    }

    pub fn ok(&self, args: &[&str]) -> Run {
        let r = self.stew(args);
        assert_eq!(r.code, 0, "stew {args:?}: {}", r.stderr);
        r
    }

    /// `stew new …`, its id.
    pub fn new_stew(&self, args: &[&str]) -> String {
        let mut all = vec!["new"];
        all.extend(args);
        self.ok(&all).stdout.trim().to_string()
    }

    pub fn root(&self, id: &str) -> PathBuf {
        self.stews.join(id)
    }

    /// A file on a stew's notes branch on the remote, if there.
    pub fn file(&self, id: &str, file: &str) -> Option<String> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.notes)
            .args(["show", &format!("refs/heads/stew/{id}:{file}")]);
        self.env.envs(&mut cmd);
        let out = cmd.output().unwrap();
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Where status says the stews it lists are placed: `{<id>: {"site", "live"}}`.
    pub fn placed(&self) -> serde_json::Value {
        let r = self.ok(&["status", "--json"]);
        let v: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
        let mut out = serde_json::Map::new();
        for s in stews(&v) {
            if !s["site"].is_null() {
                out.insert(
                    s["id"].as_str().unwrap().into(),
                    serde_json::json!({"site": s["site"], "live": s["live"]}),
                );
            }
        }
        out.into()
    }

    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        self.env.git(dir, args)
    }

    pub fn sh(&self, dir: &Path, script: &str) -> String {
        self.env.sh(dir, script)
    }
}
