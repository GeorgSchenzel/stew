//! The hub daemon: one request per connection, JSON lines (`proto`), on two sockets: the
//! host's (the host CLI, the host driver's `STEW_HUB`), which may ask anything, and the
//! boxes' (the box channel's host end), which may ask only a short list (`box_may`, and the
//! site rule of `Hub::box_call`): what a box may not ask is not there. It never touches a
//! stew's files; it reaches remotes with `git` and sites through their drivers. A request of
//! another protocol version is refused.
//!
//! Under systemd it takes its sockets from socket activation (`LISTEN_FDS`, told apart by
//! `LISTEN_FDNAMES`).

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

/// Which socket a connection came in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    /// The host's: the CLI on the host and host stews (the host is no sandbox). Anything.
    Host,
    /// The boxes' (bento's channel, handed to every process in every cell): the short list.
    Box,
}

/// What a call a box may ask needs beyond being on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Nothing: it changes no site.
    Nothing,
    /// It places or starts on the caller's own site: the site the stew named in the
    /// request's `stew` is placed on, which must be a sandbox.
    OwnSite,
    /// It runs where the stew it names is placed, which must be a sandbox (or nowhere).
    NoHostSite,
}

/// The box socket's short list: what a box may ask and what that needs, else what it asked
/// for that is not available from a box.
pub fn box_may(call: &Call) -> std::result::Result<Need, &'static str> {
    match call {
        Call::Status { .. } | Call::RepoLs => Ok(Need::Nothing),
        Call::New { site: Some(_), .. } | Call::Up { site: Some(_), .. } => Err("--site"),
        Call::New { backlog: true, .. } => Ok(Need::Nothing),
        Call::New { .. } | Call::Up { .. } | Call::Agent { .. } => Ok(Need::OwnSite),
        Call::RepoDrop { force: true, .. } => Err("--force"),
        Call::RepoAdd { .. } | Call::RepoDrop { .. } => Ok(Need::NoHostSite),
        Call::Down { .. } => Err("`stew down`"),
        Call::Export { .. } => Err("`stew export`"),
        Call::Skills => Err("`stew skills`"),
        Call::Where { .. } => Err("`stew exec` and `stew enter`"),
        Call::Attach { .. } => Err("`stew attach`"),
    }
}

pub struct Hub {
    pub paths: Paths,
    /// The host's socket (the host driver's `STEW_HUB`).
    pub socket: PathBuf,
    /// Serializes git in the mirror (concurrent fetches fight over its lock files), and
    /// holds when it was last fetched (none: not since it changed).
    mirror: Mutex<Option<Instant>>,
    /// Guards the transcripts checkout.
    pub transcripts: Mutex<()>,
    /// Stews a command is working on.
    busy: Mutex<BTreeSet<String>>,
}

/// How old the mirror may be for status, `repo ls` and resolving a repo's name.
pub const FETCH_TTL: Duration = Duration::from_secs(15);

impl Hub {
    pub fn open(paths: Paths, socket: PathBuf) -> Self {
        Hub {
            paths,
            socket,
            mirror: Mutex::new(None),
            transcripts: Mutex::new(()),
            busy: Mutex::new(BTreeSet::new()),
        }
    }

    pub fn mirror_lock(&self) -> MutexGuard<'_, Option<Instant>> {
        self.mirror.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn busy_ids(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.busy.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn handle(&self, req: Request, door: Door) -> Reply {
        let res = (|| {
            let caller = match &req.stew {
                Some(s) => crate::id::check(s).map(|_| Some(s.as_str()))?,
                None => None,
            };
            // the config is read per request, so edits apply without a restart
            let config = Config::load(&self.paths)?;
            let call = match door {
                Door::Host => req.call.clone(),
                Door::Box => self.box_call(&config, req.call.clone(), caller)?,
            };
            self.dispatch(&config, call, caller)
        })();
        match res {
            Ok(r) => r,
            Err(e) => Reply::Error {
                kind: e.kind(),
                message: e.to_string(),
            },
        }
    }

    /// A call from a box as the hub runs it: on the list (`box_may`), and on the caller's
    /// own site where it places or starts something (made explicit in the call), never on a
    /// site that is no sandbox. The caller's `stew` is its own word: what it names must be
    /// placed in a sandbox, so a box can't cause anything on a host site. Where a stew is
    /// comes from the sites, asked once here; one that can't be told is refused.
    fn box_call(&self, config: &Config, call: Call, caller: Option<&str>) -> Result<Call> {
        let need = box_may(&call)
            .map_err(|w| Error::Refused(format!("{w} is not available from a box")))?;
        let sandbox = |site: &str| {
            self.driver(config, Some(site))
                .is_ok_and(|(_, d)| d.sandbox())
        };
        match need {
            Need::Nothing => Ok(call),
            Need::NoHostSite => {
                let (Call::RepoAdd { id, .. } | Call::RepoDrop { id, .. }) = &call else {
                    unreachable!("box_may")
                };
                let on = match id.as_deref().or(caller) {
                    Some(i) => self.sites(config).placed(i)?,
                    None => None,
                };
                match on {
                    Some(site) if !sandbox(&site) => Err(Error::Refused(format!(
                        "from a box, not on {site}: it is no sandbox"
                    ))),
                    _ => Ok(call),
                }
            }
            Need::OwnSite => {
                let sites = self.sites(config);
                let only_own = || {
                    Error::Refused(
                        "from a box, only on the caller's own site: run it in a stew placed in a box"
                            .into(),
                    )
                };
                let own = match caller {
                    Some(c) => sites.placed(c).map_err(|e| {
                        Error::Refused(format!("the caller's own site can't be told: {e}"))
                    })?,
                    None => None,
                }
                .filter(|s| sandbox(s))
                .ok_or_else(only_own)?;
                let elsewhere = |id: &str, on: &str| {
                    Error::Refused(format!(
                        "stew {id} is placed on {on}: from a box, only on the caller's own site ({own})"
                    ))
                };
                let mut call = call;
                match &mut call {
                    Call::New { site, .. } => *site = Some(own.clone()),
                    Call::Up { id, site } => {
                        if let Some(on) = sites.placed(id)?.filter(|on| on != &own) {
                            return Err(elsewhere(id, &on));
                        }
                        *site = Some(own.clone());
                    }
                    Call::Agent { id, .. } => match sites.placed(id)? {
                        Some(on) if on == own => {}
                        Some(on) => return Err(elsewhere(id, &on)),
                        None => {
                            return Err(fail!(
                                "stew {id} is not placed (`stew up {id}` places it)"
                            ));
                        }
                    },
                    _ => unreachable!("box_may"),
                }
                Ok(call)
            }
        }
    }

    fn dispatch(&self, config: &Config, call: Call, caller: Option<&str>) -> Result<Reply> {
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
                config,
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
            Call::Up { id, site } => self.up(config, &id, site.as_deref()),
            Call::Down { id, force } => self.down(config, &id, force),
            Call::RepoAdd { id, repo } => self.add(config, own(id.as_deref(), caller)?, &repo),
            Call::RepoDrop { id, repo, force } => {
                self.drop_repo(config, own(id.as_deref(), caller)?, &repo, force)
            }
            Call::Agent {
                id,
                agent,
                model,
                task,
            } => self.agent(config, &id, agent.as_deref(), model.as_deref(), &task),
            Call::Status { id } => self.status(config, id.as_deref()),
            Call::RepoLs => self.repos(config),
            Call::Attach { agent } => self.attach(config, &agent),
            Call::Where {
                id,
                argv,
                no_start,
                tty,
            } => self.launch(config, &id, &argv, no_start, tty),
            Call::Export { push } => self.export(config, push),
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

/// The sockets systemd passed (socket activation: `LISTEN_PID` is us, `LISTEN_FDS` of them
/// from fd 3), each with its door by its name in `LISTEN_FDNAMES` (`box`: the boxes'; any
/// other: the host's). As `sd_listen_fds` does, they are made close-on-exec and the
/// variables are unset, so no child (a host-driver command, bento) inherits the hub's
/// sockets. Call it before any thread starts.
pub fn activated() -> Vec<(UnixListener, Door)> {
    use std::os::fd::FromRawFd;
    let var = |v: &str| std::env::var(v).ok();
    let (Some(pid), Some(fds)) = (var("LISTEN_PID"), var("LISTEN_FDS")) else {
        return vec![];
    };
    let names = var("LISTEN_FDNAMES").unwrap_or_default();
    // SAFETY: single-threaded here (see above)
    unsafe {
        for v in ["LISTEN_PID", "LISTEN_FDS", "LISTEN_FDNAMES"] {
            std::env::remove_var(v);
        }
    }
    let (Ok(pid), Ok(fds)) = (pid.parse::<u32>(), fds.parse::<i32>()) else {
        return vec![];
    };
    if pid != std::process::id() {
        return vec![];
    }
    let mut names = names.split(':');
    (0..fds)
        .map(|i| {
            let fd = 3 + i;
            let door = match names.next() {
                Some("box") => Door::Box,
                _ => Door::Host,
            };
            // SAFETY: systemd hands fds 3.. to this process as listening sockets and
            // nothing else in the process owns them
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                (UnixListener::from_raw_fd(fd), door)
            }
        })
        .collect()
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

/// Serves until killed: a thread per socket, a thread per connection.
pub fn serve(hub: Arc<Hub>, listeners: Vec<(UnixListener, Door)>) -> Result<()> {
    let threads: Vec<_> = listeners
        .into_iter()
        .map(|(listener, door)| {
            let hub = hub.clone();
            thread::spawn(move || accept(&hub, &listener, door))
        })
        .collect();
    for t in threads {
        let _ = t.join();
    }
    Ok(())
}

fn accept(hub: &Arc<Hub>, listener: &UnixListener, door: Door) {
    let addr = listener.local_addr().ok();
    let path = addr.as_ref().and_then(|a| a.as_pathname());
    eprintln!(
        "stew daemon: listening on {} ({door:?})",
        path.map_or("a socket".into(), |p| p.display().to_string())
    );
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
            if let Err(e) = connection(&hub, conn, door) {
                eprintln!("stew daemon: {e}");
            }
        });
    }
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

fn connection(hub: &Hub, conn: UnixStream, door: Door) -> std::io::Result<()> {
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
            let reply = hub.handle(req, door);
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

    /// Every call on the box socket: on the list (with what it needs), or not available.
    #[test]
    fn what_a_box_may_ask() {
        let new = |backlog, site: Option<&str>, start| Call::New {
            repos: vec!["app".into()],
            title: None,
            brief: Some("b".into()),
            backlog,
            site: site.map(String::from),
            start,
            agent: start.then(|| "claude".into()),
            model: start.then(|| "m".into()),
        };
        let id = || "brisk-otter".to_string();
        let cases = [
            (Call::Status { id: None }, Ok(Need::Nothing)),
            (Call::Status { id: Some(id()) }, Ok(Need::Nothing)),
            (Call::RepoLs, Ok(Need::Nothing)),
            (new(true, None, false), Ok(Need::Nothing)),
            (new(false, None, false), Ok(Need::OwnSite)),
            (new(false, None, true), Ok(Need::OwnSite)),
            (new(false, Some("desktop-host"), false), Err("--site")),
            (new(true, Some("desktop"), false), Err("--site")),
            (
                Call::Up {
                    id: id(),
                    site: None,
                },
                Ok(Need::OwnSite),
            ),
            (
                Call::Up {
                    id: id(),
                    site: Some("desktop".into()),
                },
                Err("--site"),
            ),
            (
                Call::RepoAdd {
                    id: None,
                    repo: "app".into(),
                },
                Ok(Need::NoHostSite),
            ),
            (
                Call::RepoDrop {
                    id: Some(id()),
                    repo: "app".into(),
                    force: false,
                },
                Ok(Need::NoHostSite),
            ),
            (
                Call::RepoDrop {
                    id: None,
                    repo: "app".into(),
                    force: true,
                },
                Err("--force"),
            ),
            (
                Call::Agent {
                    id: id(),
                    agent: None,
                    model: None,
                    task: "t".into(),
                },
                Ok(Need::OwnSite),
            ),
            (
                Call::Down {
                    id: id(),
                    force: false,
                },
                Err("`stew down`"),
            ),
            (
                Call::Down {
                    id: id(),
                    force: true,
                },
                Err("`stew down`"),
            ),
            (Call::Export { push: true }, Err("`stew export`")),
            (Call::Skills, Err("`stew skills`")),
            (
                Call::Where {
                    id: id(),
                    argv: vec!["sh".into()],
                    no_start: false,
                    tty: false,
                },
                Err("`stew exec` and `stew enter`"),
            ),
            (
                Call::Attach {
                    agent: "claude-1".into(),
                },
                Err("`stew attach`"),
            ),
        ];
        for (call, want) in cases {
            assert_eq!(box_may(&call), want, "{call:?}");
        }
    }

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
