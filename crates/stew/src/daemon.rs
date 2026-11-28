//! The hub daemon: one request per connection, JSON lines (`proto`), on one socket that the
//! host CLI and the stews (the box channel's host end, the host driver's `STEW_HUB`) share.
//! It never touches a stew's files; it reaches remotes with `git` and sites through their
//! drivers. A request of another protocol version is refused.
//!
//! Under systemd it takes its socket from socket activation (`LISTEN_FDS`, fd 3).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io::{BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{fs, thread};

use crate::config::Config;
use crate::error::{Error, Result, fail};
use crate::mirror::{Branch, Mirror};
use crate::paths::Paths;
use crate::proto::{Call, Reply, Request, VERSION, send};
use crate::state::StateFile;

pub struct Hub {
    pub paths: Paths,
    /// The socket this hub listens on (the host driver's `STEW_HUB`).
    pub socket: PathBuf,
    /// Serializes git in the mirror (concurrent fetches fight over its lock files), and
    /// holds when it was last fetched (none: not since it changed).
    mirror: Mutex<Option<Instant>>,
    /// Guards the transcripts checkout.
    pub transcripts: Mutex<()>,
    pub state: Mutex<StateFile>,
    /// Stews a command is working on.
    busy: Mutex<BTreeSet<String>>,
}

/// How old the mirror may be for status, `repo ls` and resolving a repo's name.
pub const FETCH_TTL: Duration = Duration::from_secs(15);

impl Hub {
    pub fn open(paths: Paths, socket: PathBuf) -> Result<Self> {
        let state = StateFile::load(&paths.state_file())?;
        Ok(Hub {
            paths,
            socket,
            mirror: Mutex::new(None),
            transcripts: Mutex::new(()),
            state: Mutex::new(state),
            busy: Mutex::new(BTreeSet::new()),
        })
    }

    pub fn mirror_lock(&self) -> MutexGuard<'_, Option<Instant>> {
        self.mirror.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn busy_ids(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.busy.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn handle(&self, req: Request) -> Reply {
        let res = match &req.stew {
            Some(s) => crate::id::check(s).map(|_| Some(s.as_str())),
            None => Ok(None),
        }
        .and_then(|caller| self.dispatch(req.call.clone(), caller));
        match res {
            Ok(r) => r,
            Err(e) => Reply::Error {
                kind: e.kind(),
                message: e.to_string(),
            },
        }
    }

    fn dispatch(&self, call: Call, caller: Option<&str>) -> Result<Reply> {
        // the config is read per request, so edits apply without a restart
        let config = Config::load(&self.paths)?;
        match call {
            Call::New {
                repos,
                title,
                brief,
                backlog,
                site,
                start,
                agent,
                model,
            } => self.new_stew(
                &config,
                crate::ops::NewArgs {
                    repos,
                    title,
                    brief,
                    backlog,
                    site,
                    start,
                    agent,
                    model,
                    from: caller.map(String::from),
                },
            ),
            Call::Up { id, site } => self.up(&config, &id, site.as_deref()),
            Call::Down { id, force } => self.down(&config, &id, force),
            Call::RepoAdd { id, repo } => self.add(&config, own(id.as_deref(), caller)?, &repo),
            Call::RepoDrop { id, repo, force } => {
                self.drop_repo(&config, own(id.as_deref(), caller)?, &repo, force)
            }
            Call::Agent {
                id,
                agent,
                model,
                task,
            } => self.agent(&config, &id, agent.as_deref(), model.as_deref(), &task),
            Call::Status { id } => self.status(&config, id.as_deref()),
            Call::RepoLs => self.repos(&config),
            Call::Attach { agent } => self.attach(&agent),
            Call::Where {
                id,
                argv,
                no_start,
                tty,
            } => self.launch(&config, &id, &argv, no_start, tty),
            Call::Export { push } => self.export(&config, push),
            Call::Skills => {
                // one assembly at a time (they share the temporary names)
                let _lock = self.mirror_lock();
                let mut warnings = Vec::new();
                let repo = match config.skills.as_deref() {
                    Some(remote) => {
                        let checkout = self.paths.skills_repo();
                        let remote = crate::url::normalize(remote)?;
                        if let Err(e) = crate::skills::update_repo(&checkout, &remote) {
                            warnings.push(format!("{e} (using the last fetched state)"));
                        }
                        checkout.join(".git").is_dir().then_some(checkout)
                    }
                    None => None,
                };
                warnings.extend(crate::skills::assemble(
                    &self.paths.skills(),
                    repo.as_deref(),
                )?);
                Ok(Reply::Done { warnings })
            }
        }
    }

    pub fn mirror(&self, config: &Config) -> Result<Mirror> {
        let remote = crate::url::normalize(config.artifacts(&self.paths)?)?;
        Ok(Mirror::new(self.paths.mirror(), remote))
    }

    /// Every `stew/*` branch with its files, fetched first when the last fetch is older than
    /// `ttl` (zero: always). A failed fetch is a warning: the last fetched state is used.
    pub fn branches(
        &self,
        config: &Config,
        ttl: Duration,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Branch>> {
        let mirror = self.mirror(config)?;
        let mut last = self.mirror_lock();
        mirror.ensure()?;
        if last.is_none_or(|t| t.elapsed() >= ttl || ttl.is_zero()) {
            match mirror.fetch() {
                Ok(()) => *last = Some(Instant::now()),
                Err(e) => warnings.push(format!("{e} (using the last fetched state)")),
            }
        }
        mirror.branches()
    }

    /// The next `branches` fetches (a stew's notes were pushed from where it is placed).
    pub fn mirror_changed(&self) {
        *self.mirror_lock() = None;
    }
}

/// The stew a `repo` call names, else the caller's own.
fn own<'a>(id: Option<&'a str>, caller: Option<&'a str>) -> Result<&'a str> {
    id.or(caller)
        .ok_or_else(|| fail!("which stew? (`stew repo … <id> <repo>`, or run it in a stew)"))
}

/// The socket systemd passed (socket activation: `LISTEN_PID` is us, `LISTEN_FDS` ≥ 1:
/// fd 3), if any. As `sd_listen_fds` does, it is made close-on-exec and the variables are
/// unset, so no child (a host-driver command, bento) inherits the hub's socket. Call it
/// before any thread starts.
pub fn activated() -> Option<UnixListener> {
    use std::os::fd::FromRawFd;
    let pid: u32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    let fds: u32 = std::env::var("LISTEN_FDS").ok()?.parse().ok()?;
    if pid != std::process::id() || fds < 1 {
        return None;
    }
    // SAFETY: single-threaded here (see above); systemd hands fd 3 to this process as a
    // listening socket and nothing else in the process owns it.
    unsafe {
        for var in ["LISTEN_PID", "LISTEN_FDS", "LISTEN_FDNAMES"] {
            std::env::remove_var(var);
        }
        libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC);
        Some(UnixListener::from_raw_fd(3))
    }
}

/// Binds `socket` (replacing a stale socket file, refusing a live one), owner-only.
pub fn bind(socket: &Path) -> Result<UnixListener> {
    if let Some(dir) = socket.parent() {
        fs::create_dir_all(dir)?;
    }
    if socket.exists() {
        if UnixStream::connect(socket).is_ok() {
            return Err(fail!("a daemon already listens on {}", socket.display()));
        }
        fs::remove_file(socket)?;
    }
    let listener =
        UnixListener::bind(socket).map_err(|e| fail!("cannot bind {}: {e}", socket.display()))?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Serves until killed, a thread per connection.
pub fn serve(hub: Arc<Hub>, listener: UnixListener) -> Result<()> {
    eprintln!("stew daemon: listening on {}", hub.socket.display());
    for conn in listener.incoming() {
        let conn = match conn {
            Ok(c) => c,
            Err(e) => {
                eprintln!("stew daemon: accept: {e}");
                thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        let hub = hub.clone();
        thread::spawn(move || {
            if let Err(e) = connection(&hub, conn) {
                eprintln!("stew daemon: {e}");
            }
        });
    }
    Ok(())
}

thread_local! {
    /// The connection this thread serves, when its client asked for progress lines.
    static PROGRESS: RefCell<Option<UnixStream>> = const { RefCell::new(None) };
}

/// A step a command is on: in the daemon's log, and to the client when it asked for
/// progress (only from the thread serving it; a lost line is no error).
pub fn progress(line: &str) {
    eprintln!("stew daemon: {line}");
    PROGRESS.with(|p| {
        if let Some(conn) = p.borrow_mut().as_mut() {
            let _ = send(conn, &Reply::Progress { line: line.into() });
        }
    });
}

/// A request line as the hub takes it: of its own protocol version only (checked before the
/// call is read: another version's calls may not parse).
pub fn parse_request(line: &str) -> Result<Request> {
    let v: serde_json::Value = serde_json::from_str(line).map_err(|e| fail!("bad request: {e}"))?;
    let theirs = v.get("version").and_then(serde_json::Value::as_u64);
    if theirs != Some(u64::from(VERSION)) {
        let theirs = theirs.map_or("none".into(), |t| t.to_string());
        return Err(Error::Refused(format!(
            "this client speaks protocol {theirs} and the hub {VERSION}: rebuild stew, so the \
             CLI, the in-box client and the daemon are one build (and restart the daemon)"
        )));
    }
    serde_json::from_value(v).map_err(|e| fail!("bad request: {e}"))
}

fn connection(hub: &Hub, conn: UnixStream) -> std::io::Result<()> {
    // one line, of bounded size (a longer one reads as cut off)
    let mut r = BufReader::new((&conn).take(crate::proto::MAX_REQUEST));
    let mut line = String::new();
    if std::io::BufRead::read_line(&mut r, &mut line)? == 0 {
        return Ok(());
    }
    let reply = match parse_request(&line) {
        Ok(req) => {
            if req.progress {
                PROGRESS.with(|p| *p.borrow_mut() = conn.try_clone().ok());
            }
            let reply = hub.handle(req);
            PROGRESS.with(|p| *p.borrow_mut() = None);
            reply
        }
        Err(e) => Reply::Error {
            kind: e.kind(),
            message: e.to_string(),
        },
    };
    send(&mut &conn, &reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::ErrorKind;

    #[test]
    fn other_versions_are_refused() {
        let ok = format!("{{\"version\":{VERSION},\"call\":\"skills\"}}\n");
        assert_eq!(parse_request(&ok).unwrap().call, Call::Skills);
        for line in [
            "{\"call\":\"skills\"}".to_string(),
            "{\"version\":6,\"call\":\"ls\"}".into(),
            format!("{{\"version\":{},\"call\":\"what\"}}", VERSION + 1),
        ] {
            let e = parse_request(&line).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Refused, "{line}");
            assert!(e.to_string().contains("rebuild"), "{e}");
        }
        assert!(parse_request("{").is_err());
    }
}
