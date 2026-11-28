//! The host driver: no isolation. A stew's root is `<dir>/<id>` (default
//! `~/projects/stews/<id>`) on the hub's host, `exec` a local process in it, no ports of its
//! own. For what bento can't do (bento itself: no KVM in a box) and for stew's own tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use super::{Driver, ExecOpts, Launch, Output, Port, Status, hc_session, run};
use crate::error::{Result, fail};
use crate::id;

pub struct Host {
    dir: PathBuf,
    /// The hub's socket, `STEW_HUB` for processes in its stews.
    hub: PathBuf,
}

impl Host {
    pub fn new(dir: PathBuf, hub: PathBuf) -> Self {
        Host { dir, hub }
    }

    fn root_dir(&self, id: &str) -> Result<PathBuf> {
        id::check(id)?;
        Ok(self.dir.join(id))
    }

    /// The root, which must be a real dir (not a symlink).
    fn existing_root(&self, id: &str) -> Result<Option<PathBuf>> {
        let root = self.root_dir(id)?;
        match fs::symlink_metadata(&root) {
            Ok(m) if m.is_dir() => Ok(Some(root)),
            Ok(_) => Err(fail!("{} is not a dir", root.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(fail!("{}: {e}", root.display())),
        }
    }

    fn env(&self, id: &str) -> Vec<(String, String)> {
        vec![
            ("STEW_HUB".into(), format!("unix:{}", self.hub.display())),
            ("HC_SESSION".into(), hc_session(id)),
        ]
    }
}

impl Driver for Host {
    fn create(&self, id: &str) -> Result<bool> {
        let root = self.root_dir(id)?;
        fs::create_dir_all(&self.dir).map_err(|e| fail!("{}: {e}", self.dir.display()))?;
        match fs::create_dir(&root) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.existing_root(id)?;
                Ok(false)
            }
            Err(e) => Err(fail!("cannot create {}: {e}", root.display())),
        }
    }

    fn start(&self, id: &str) -> Result<Vec<String>> {
        match self.existing_root(id)? {
            Some(_) => Ok(vec![]),
            None => Err(fail!("stew {id} has no dir on this site")),
        }
    }

    /// Stops nothing (no cell to stop on a host): says which processes work in the root
    /// (by their cwd, from /proc), since what they change from here on is lost.
    fn stop(&self, id: &str) -> Result<Vec<String>> {
        let Some(root) = self.existing_root(id)? else {
            return Ok(vec![]);
        };
        let root = root.canonicalize().unwrap_or(root);
        let mut pids: Vec<String> = fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .bytes()
                    .all(|b| b.is_ascii_digit())
            })
            .filter(|e| fs::read_link(e.path().join("cwd")).is_ok_and(|c| c.starts_with(&root)))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        if pids.is_empty() {
            return Ok(vec![]);
        }
        pids.sort_by_key(|p| p.parse::<u64>().unwrap_or(0));
        Ok(vec![format!(
            "processes still run in {} (pids {}): the host driver stops nothing, and what they change from here on is lost",
            root.display(),
            pids.join(" ")
        )])
    }

    fn remove(&self, id: &str) -> Result<()> {
        if let Some(root) = self.existing_root(id)? {
            fs::remove_dir_all(&root)
                .map_err(|e| fail!("cannot remove {}: {e}", root.display()))?;
        }
        Ok(())
    }

    fn stews(&self) -> Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(fail!("{}: {e}", self.dir.display())),
        };
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                out.insert(e.file_name().to_string_lossy().into_owned(), "up".into());
            }
        }
        Ok(out)
    }

    fn launch(&self, id: &str, argv: &[String], opts: &ExecOpts) -> Result<Launch> {
        let root = self
            .existing_root(id)?
            .ok_or_else(|| fail!("stew {id} has no dir on this site"))?;
        if argv.is_empty() {
            return Err(fail!("no command"));
        }
        let cwd = match &opts.cwd {
            None => root,
            Some(c) => {
                super::check_cwd(c)?;
                let dir = root.join(c);
                if !dir.is_dir() {
                    return Err(fail!("no dir {c} in stew {id}"));
                }
                dir
            }
        };
        Ok(Launch {
            argv: argv.to_vec(),
            cwd: Some(cwd),
            env: self.env(id),
        })
    }

    fn enter(&self, id: &str) -> Result<Launch> {
        // run by the client, so its own SHELL applies
        let sh = ["sh", "-c", "exec \"${SHELL:-sh}\""].map(String::from);
        self.launch(id, &sh, &ExecOpts::default())
    }

    fn exec(
        &self,
        id: &str,
        argv: &[String],
        stdin: Option<&[u8]>,
        cwd: Option<&str>,
        _no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output> {
        if self.existing_root(id)?.is_none() {
            return Ok(Output {
                status: Status::NoBox,
                stdout: vec![],
                stderr: vec![],
            });
        }
        let opts = ExecOpts {
            cwd: cwd.map(String::from),
            ..ExecOpts::default()
        };
        let launch = self.launch(id, argv, &opts)?;
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        Ok(Output {
            status: Status::Exited(code),
            stdout,
            stderr,
        })
    }

    fn exec_site(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        _no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output> {
        if !self.dir.is_dir() {
            return Ok(Output {
                status: Status::NoBox,
                stdout: vec![],
                stderr: vec![],
            });
        }
        let launch = Launch {
            argv: argv.to_vec(),
            cwd: Some(self.dir.clone()),
            env: vec![],
        };
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        Ok(Output {
            status: Status::Exited(code),
            stdout,
            stderr,
        })
    }

    fn base(&self) -> String {
        self.dir.to_string_lossy().into_owned()
    }

    fn ports(&self, _id: &str) -> Result<Vec<Port>> {
        Ok(vec![])
    }

    fn sandbox(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Host::new(tmp.path().join("stews"), "/run/hub.sock".into());
        let id = "brisk-otter";
        assert!(h.stews().unwrap().is_empty());
        assert_eq!(
            h.exec_site(&["true".into()], None, true, None)
                .unwrap()
                .status,
            Status::NoBox
        );
        assert_eq!(
            h.exec(id, &["true".into()], None, None, false, None)
                .unwrap()
                .status,
            Status::NoBox
        );
        assert!(h.create(id).unwrap());
        let root = h.root(id).unwrap();
        assert!(root.ends_with("stews/brisk-otter"));
        assert!(!h.create(id).unwrap(), "there already");
        assert_eq!(h.stews().unwrap()[id], "up");

        let sh = |s: &str| vec!["sh".to_string(), "-c".into(), s.into()];
        let out = h
            .exec(
                id,
                &sh("pwd; echo $STEW_HUB $HC_SESSION; cat"),
                Some(b"in"),
                None,
                true,
                None,
            )
            .unwrap();
        assert!(out.ok());
        assert_eq!(
            out.stdout(),
            format!("{root}\nunix:/run/hub.sock stew-brisk-otter\nin")
        );
        let out = h.exec_site(&sh("pwd"), None, true, None).unwrap();
        assert_eq!(out.stdout(), format!("{}\n", h.base()));

        // a dir relative to the root, or absolute; never '..'
        fs::create_dir(tmp.path().join("stews/brisk-otter/sub")).unwrap();
        let pwd = |cwd| h.exec(id, &["pwd".into()], None, Some(cwd), false, None);
        assert_eq!(pwd("sub").unwrap().stdout(), format!("{root}/sub\n"));
        let abs = tmp.path().to_string_lossy().into_owned();
        assert_eq!(pwd(&abs).unwrap().stdout(), format!("{abs}\n"));
        assert!(pwd("../x").is_err() && pwd("sub/../..").is_err() && pwd("").is_err());

        h.remove(id).unwrap();
        assert!(h.stews().unwrap().is_empty());
        h.remove(id).unwrap();
    }

    #[test]
    fn refuses_bad_ids_and_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Host::new(tmp.path().to_path_buf(), "/s".into());
        assert!(h.create("../x").is_err());
        assert!(h.create("a/b").is_err());
        // a root that is a symlink is never followed by remove
        let outside = tmp.path().join("outside-keep");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("precious"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, tmp.path().join("l-0000")).unwrap();
        assert!(h.remove("l-0000").is_err());
        assert!(outside.join("precious").exists());
    }
}
