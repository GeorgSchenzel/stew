//! The host driver: no isolation. A stew's root is `<dir>/<id>` (default
//! `~/projects/stews/<id>`) on the hub's host, `exec` a local process in it, no ports of its
//! own. For what bento can't do (bento itself: no KVM in a box) and for stew's own tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Driver, ExecOpts, Launch, Output, Port, StdoutReader, hc_session, run, run_stream};
use crate::error::{Result, fail};
use crate::id;

/// How long stopping a stew's own hc core may take.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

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
            ("STEW_HUB".into(), self.hub.to_string_lossy().into_owned()),
            ("HC_SESSION".into(), hc_session(id)),
        ]
    }
}

impl Driver for Host {
    fn create(&self, id: &str, _env: &[(String, String)]) -> Result<()> {
        let root = self.root_dir(id)?;
        fs::create_dir_all(&self.dir).map_err(|e| fail!("{}: {e}", self.dir.display()))?;
        match fs::create_dir(&root) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(fail!("{} is there already", root.display()))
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

    /// Stops the stew's own hc core there, its terminals with it (it would outlive the dir,
    /// its agents with it); no hc there (127) is nothing to stop. There is no cell to stop on
    /// a host: then it says which processes still work in the root (by their cwd, from
    /// /proc), since what they change from here on is lost.
    fn stop(&self, id: &str) -> Result<Vec<String>> {
        let Some(root) = self.existing_root(id)? else {
            return Ok(vec![]);
        };
        let hc = ["hc", "server", "stop", "--json"].map(String::from);
        let out = self
            .exec(id, &hc, None, true, Some(STOP_TIMEOUT))
            .map_err(|e| fail!("stopping {id}'s runtime core failed: {e}"))?;
        if !matches!(out.code, 0 | 127) {
            return Err(fail!(
                "stopping {id}'s runtime core failed: {}",
                out.reason()
            ));
        }
        let root = root.canonicalize().unwrap_or(root);
        let mut pids = pids_in(&root);
        if pids.is_empty() {
            return Ok(vec![]);
        }
        pids.sort_unstable();
        let pids: Vec<String> = pids.iter().map(u64::to_string).collect();
        Ok(vec![format!(
            "processes still run in {} (pids {}): the host driver stops only the stew's hc core, and what they change from here on is lost",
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

    fn launch(&self, id: &str, argv: &[String], _opts: &ExecOpts) -> Result<Launch> {
        let root = self
            .existing_root(id)?
            .ok_or_else(|| fail!("stew {id} has no dir on this site"))?;
        if argv.is_empty() {
            return Err(fail!("no command"));
        }
        Ok(Launch {
            argv: argv.to_vec(),
            cwd: Some(root),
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
        _no_start: bool,
        timeout: Option<Duration>,
    ) -> Result<Output> {
        let launch = self.launch(id, argv, &ExecOpts::default())?;
        let (code, stdout, stderr) = run(&launch, stdin, timeout)?;
        Ok(Output {
            code,
            stdout,
            stderr,
        })
    }

    fn exec_site(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        _no_start: bool,
        idle: Option<Duration>,
        read: &mut StdoutReader,
    ) -> Result<Option<(Output, Result<()>)>> {
        if !self.dir.is_dir() {
            return Ok(None);
        }
        let launch = Launch {
            argv: argv.to_vec(),
            cwd: Some(self.dir.clone()),
            env: vec![],
        };
        run_stream(&launch, stdin, idle, read).map(Some)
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

/// The processes whose working directory is under `root`.
#[cfg(target_os = "linux")]
fn pids_in(root: &Path) -> Vec<u64> {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.parse::<u64>().ok()?, e.path())))
        .filter(|(_, p)| fs::read_link(p.join("cwd")).is_ok_and(|c| c.starts_with(root)))
        .map(|(pid, _)| pid)
        .collect()
}

/// The processes whose working directory is under `root` (libproc: macOS has no /proc).
/// Processes of other users are skipped (their cwd can't be read).
#[cfg(target_os = "macos")]
fn pids_in(root: &Path) -> Vec<u64> {
    use std::ffi::CStr;
    use std::mem::{size_of, zeroed};
    // SAFETY: a null buffer asks for the count only
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return vec![];
    }
    // room for processes started meanwhile
    let mut pids = vec![0 as libc::pid_t; n as usize + 64];
    let bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: the buffer holds `bytes` bytes; the return is the number of pids written
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(n.max(0) as usize);
    pids.into_iter()
        .filter(|&pid| pid > 0)
        .filter(|&pid| {
            // SAFETY: plain C struct, all zeroes is valid
            let mut info: libc::proc_vnodepathinfo = unsafe { zeroed() };
            let size = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
            // SAFETY: the buffer is one proc_vnodepathinfo of `size` bytes
            let got = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDVNODEPATHINFO,
                    0,
                    (&raw mut info).cast(),
                    size,
                )
            };
            if got != size {
                return false;
            }
            // vip_path is a NUL-terminated char[MAXPATHLEN], split in 32 rows by libc
            let raw = &info.pvi_cdir.vip_path;
            // SAFETY: [[c_char; 32]; 32] is 1024 contiguous c_chars
            let flat: &[u8; 1024] = unsafe { &*(raw as *const _ as *const [u8; 1024]) };
            CStr::from_bytes_until_nul(flat)
                .ok()
                .and_then(|c| c.to_str().ok())
                .is_some_and(|c| Path::new(c).starts_with(root))
        })
        .map(|pid| pid as u64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pids_in_finds_a_process_by_its_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.join("deep");
        fs::create_dir(&dir).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .current_dir(&dir)
            .spawn()
            .unwrap();
        let pid = u64::from(child.id());
        let found = pids_in(&root);
        let elsewhere = pids_in(Path::new("/nonexistent-stew-root"));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found.contains(&pid), "{pid} not in {found:?}");
        assert!(!elsewhere.contains(&pid));
    }

    #[test]
    fn lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        // resolved: on macOS the temp dir is under /tmp, a link to /private/tmp, and `pwd`
        // in a stew prints the resolved path
        let base = tmp.path().canonicalize().unwrap();
        let h = Host::new(base.join("stews"), "/run/hub.sock".into());
        let id = "brisk-otter";
        assert!(h.stews().unwrap().is_empty());
        assert!(
            h.exec_site(&["true".into()], None, true, None, &mut |_| Ok(()))
                .unwrap()
                .is_none()
        );
        assert!(h.exec(id, &["true".into()], None, false, None).is_err());
        h.create(id, &[]).unwrap();
        let root = h.root(id).unwrap();
        assert!(root.ends_with("stews/brisk-otter"));
        assert!(h.create(id, &[]).is_err(), "there already");
        assert_eq!(h.stews().unwrap()[id], "up");

        let sh = |s: &str| vec!["sh".to_string(), "-c".into(), s.into()];
        let out = h
            .exec(
                id,
                &sh("pwd; echo $STEW_HUB $HC_SESSION; cat"),
                Some(b"in"),
                true,
                None,
            )
            .unwrap();
        assert!(out.ok());
        assert_eq!(
            out.stdout(),
            format!("{root}\n/run/hub.sock stew-brisk-otter\nin")
        );
        let mut pwd = String::new();
        let (out, read) = h
            .exec_site(&sh("pwd"), None, true, None, &mut |r| {
                r.read_to_string(&mut pwd)?;
                Ok(())
            })
            .unwrap()
            .unwrap();
        assert!(out.ok() && read.is_ok());
        assert_eq!(pwd, format!("{}\n", h.base()));

        h.remove(id).unwrap();
        assert!(h.stews().unwrap().is_empty());
        h.remove(id).unwrap();
    }

    #[test]
    fn refuses_bad_ids_and_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Host::new(tmp.path().to_path_buf(), "/s".into());
        assert!(h.create("../x", &[]).is_err());
        assert!(h.create("a/b", &[]).is_err());
        // a root that is a symlink is never followed by remove
        let outside = tmp.path().join("outside-keep");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("precious"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, tmp.path().join("l-0000")).unwrap();
        assert!(h.remove("l-0000").is_err());
        assert!(outside.join("precious").exists());
    }
}
