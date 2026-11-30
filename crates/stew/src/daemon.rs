//! The hub daemon: one request per connection, JSON lines (`proto`). The host's socket (the
//! host CLI, the host driver's `STEW_HUB`) takes any `Call`. A box reaches a socket of its
//! site, which takes a `BoxCall`: what a box may not ask is not in that type, and the site a
//! call acts on is the socket's, never the caller's word. The daemon never touches a stew's
//! files; it reaches remotes with `git` and sites through their drivers. A request of another
//! protocol version is refused.
//!
//! Under systemd it takes its sockets from socket activation (`LISTEN_FDS`, told apart by
//! `LISTEN_FDNAMES`: `host`, else the name of the site whose boxes' socket it is).

use std::cell::RefCell;
use std::collections::BTreeMap;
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
use crate::proto::{BoxCall, Call, Reply, Request, VERSION, send};
use crate::status::{Clones, Warn};
use serde::de::DeserializeOwned;

/// Which socket a connection came in on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Door {
    /// The host's: the CLI on the host and host stews (the host is no sandbox). Any `Call`.
    Host,
    /// The socket of this site's boxes (bento's channel, handed to every process in every
    /// cell): a `BoxCall`, on this site.
    Box(String),
}

pub struct Hub {
    pub paths: Paths,
    /// The host's socket (the host driver's `STEW_HUB`).
    pub socket: PathBuf,
    /// Serializes git in the mirror (concurrent fetches fight over its lock files), and
    /// holds when it was last fetched.
    mirror: Mutex<Option<Instant>>,
    /// Guards the transcripts checkout.
    pub transcripts: Mutex<()>,
    /// Stews a command is working on, each with what it is doing.
    busy: Mutex<BTreeMap<String, &'static str>>,
    /// Each stew's repo state as status last read it (`status::CLONES_TTL`): a slot per stew,
    /// held across its read, so a stew is read once at a time and no other stew waits for it.
    clones: Mutex<BTreeMap<String, Arc<Mutex<Option<Clones>>>>>,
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
            busy: Mutex::new(BTreeMap::new()),
            clones: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn mirror_lock(&self) -> MutexGuard<'_, Option<Instant>> {
        self.mirror.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn busy_ids(&self) -> MutexGuard<'_, BTreeMap<String, &'static str>> {
        self.busy.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A stew's slot of repo state (made empty when it has none).
    pub fn clones_slot(&self, id: &str) -> Arc<Mutex<Option<Clones>>> {
        let mut all = self.clones.lock().unwrap_or_else(|p| p.into_inner());
        all.entry(id.to_string()).or_default().clone()
    }

    /// Drops a stew's repo state: a command changed it (a read still running keeps its slot,
    /// which nobody asks again).
    pub fn forget_clones(&self, id: &str) {
        let mut all = self.clones.lock().unwrap_or_else(|p| p.into_inner());
        all.remove(id);
    }

    /// Answers a request: `run` gets the config and the stew the client says it runs in.
    fn answer(
        &self,
        stew: Option<&str>,
        run: impl FnOnce(&Config, Option<&str>) -> Result<Reply>,
    ) -> Reply {
        let res = (|| {
            if let Some(s) = stew {
                crate::id::check(s)?;
            }
            // the config is read per request, so edits apply without a restart
            run(&Config::load(&self.paths)?, stew)
        })();
        res.unwrap_or_else(|e| error_reply(&e))
    }

    pub fn handle(&self, req: Request) -> Reply {
        self.answer(req.stew.as_deref(), |config, caller| {
            self.dispatch(config, req.call, caller)
        })
    }

    pub fn handle_box(&self, site: &str, req: Request<BoxCall>) -> Reply {
        self.answer(req.stew.as_deref(), |config, caller| {
            self.box_dispatch(config, site, req.call, caller)
        })
    }

    /// A box's call, on the site its socket belongs to, which must be one of boxes. A stew it
    /// names is on that site or on none: nothing a box asks reaches another site.
    fn box_dispatch(
        &self,
        config: &Config,
        site: &str,
        call: BoxCall,
        caller: Option<&str>,
    ) -> Result<Reply> {
        let (site, driver) = self.driver(config, Some(site))?;
        if !driver.sandbox() {
            return Err(Error::Refused(format!(
                "site {site} is no box: its socket takes nothing"
            )));
        }
        let here = |id: &str| match self.placed(config, id)? {
            Some(on) if on != site => Err(Error::Refused(format!(
                "stew {id} is placed on {on}: from a box, only what is on its own site ({site})"
            ))),
            _ => Ok(()),
        };
        match call {
            BoxCall::New {
                repos,
                title,
                brief,
                backlog,
                start,
                agent,
                model,
                account,
            } => self.new_stew(
                config,
                crate::ops::NewArgs {
                    repos,
                    title,
                    brief,
                    backlog,
                    site: (!backlog).then_some(site),
                    start,
                    agent,
                    model,
                    account,
                    from: caller.map(String::from),
                },
            ),
            // `up` refuses one placed on another site than the one named
            BoxCall::Up { id } => self.up(config, &id, Some(&site)),
            BoxCall::Push { id } | BoxCall::Pull { id } if caller != Some(id.as_str()) => {
                Err(Error::Refused(format!(
                    "from a box, only its own stew is pushed and pulled ({})",
                    caller.unwrap_or("this one runs in none")
                )))
            }
            BoxCall::Push { id } => {
                here(&id)?;
                self.sync(config, &id, false)
            }
            BoxCall::Pull { id } => {
                here(&id)?;
                self.sync(config, &id, true)
            }
            BoxCall::RepoAdd { id, repo } => {
                let id = own(id.as_deref(), caller)?;
                here(id)?;
                self.add(config, id, &repo)
            }
            BoxCall::RepoDrop { id, repo } => {
                let id = own(id.as_deref(), caller)?;
                here(id)?;
                self.drop_repo(config, id, &repo, false)
            }
            BoxCall::Agent {
                id,
                agent,
                model,
                account,
                task,
            } => {
                here(&id)?;
                self.agent(
                    config,
                    &id,
                    agent.as_deref(),
                    model.as_deref(),
                    account.as_deref(),
                    &task,
                )
            }
            BoxCall::Status { id } => self.status(config, id.as_deref(), Warn::Own(caller)),
            BoxCall::RepoLs => self.repos(config),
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
                account,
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
                    account,
                    from: caller.map(String::from),
                },
            ),
            Call::Up { id, site } => self.up(config, &id, site.as_deref()),
            Call::Down { id, force, done } => self.down(config, &id, force, done),
            Call::Set { id, key, value } => self.set(config, &id, &key, &value),
            Call::Push { id } => self.sync(config, &id, false),
            Call::Pull { id } => self.sync(config, &id, true),
            Call::RepoAdd { id, repo } => self.add(config, own(id.as_deref(), caller)?, &repo),
            Call::RepoDrop { id, repo, force } => {
                self.drop_repo(config, own(id.as_deref(), caller)?, &repo, force)
            }
            Call::Agent {
                id,
                agent,
                model,
                account,
                task,
            } => self.agent(
                config,
                &id,
                agent.as_deref(),
                model.as_deref(),
                account.as_deref(),
                &task,
            ),
            Call::Status { id } => self.status(config, id.as_deref(), Warn::Every),
            Call::RepoLs => self.repos(config),
            Call::Where {
                id,
                argv,
                no_start,
                tty,
            } => self.launch(config, &id, &argv, no_start, tty),
            Call::Export { push } => self.export(config, push),
            Call::Reconnect => self.reconnect(config),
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
}

/// The stew a `repo` call names, else the caller's own.
fn own<'a>(id: Option<&'a str>, caller: Option<&'a str>) -> Result<&'a str> {
    id.or(caller)
        .ok_or_else(|| fail!("which stew? (`stew repo … <id> <repo>`, or run it in a stew)"))
}

/// The sockets systemd passed (socket activation: `LISTEN_PID` is us, `LISTEN_FDS` of them
/// from fd 3), each with its door by its name in `LISTEN_FDNAMES` (`host`: the host's; any
/// other: the boxes' of the site of that name). As `sd_listen_fds` does, they are made close-on-exec and the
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
                Some("host") => Door::Host,
                name => Door::Box(name.unwrap_or_default().into()),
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
            thread::spawn(move || accept(&hub, &listener, &door))
        })
        .collect();
    for t in threads {
        let _ = t.join();
    }
    Ok(())
}

fn accept(hub: &Arc<Hub>, listener: &UnixListener, door: &Door) {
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
        let (hub, door) = (hub.clone(), door.clone());
        thread::spawn(move || {
            if let Err(e) = connection(&hub, conn, &door) {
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
pub fn parse_request<C: DeserializeOwned>(line: &str) -> Result<Request<C>> {
    let v: serde_json::Value = serde_json::from_str(line).map_err(|e| fail!("bad request: {e}"))?;
    let theirs = v.get("version").and_then(serde_json::Value::as_u64);
    if theirs != Some(u64::from(VERSION)) {
        let theirs = theirs.map_or("none".into(), |t| t.to_string());
        return Err(Error::Refused(format!(
            "this client speaks protocol {theirs} and the hub {VERSION}: rebuild stew, so the \
             CLI and the daemon are one build (and restart the daemon)"
        )));
    }
    serde_json::from_value(v).map_err(|e| fail!("bad request: {e}"))
}

fn error_reply(e: &Error) -> Reply {
    Reply::Error {
        kind: e.kind(),
        message: e.to_string(),
    }
}

fn connection(hub: &Hub, conn: UnixStream, door: &Door) -> std::io::Result<()> {
    // one line, of bounded size (a longer one reads as cut off)
    let mut r = BufReader::new((&conn).take(crate::proto::MAX_REQUEST));
    let mut line = String::new();
    if std::io::BufRead::read_line(&mut r, &mut line)? == 0 {
        return Ok(());
    }
    let progress = |on: bool| {
        if on {
            PROGRESS.with(|p| *p.borrow_mut() = conn.try_clone().ok());
        }
    };
    let reply = match door {
        Door::Host => parse_request(&line).map(|req: Request| {
            progress(req.progress);
            hub.handle(req)
        }),
        // what does not parse as a box's call is not a box's to ask
        Door::Box(site) => parse_request(&line)
            .map_err(|e| match e {
                Error::Fail(m) => Error::Refused(format!("not available from a box: {m}")),
                e => e,
            })
            .map(|req: Request<BoxCall>| {
                progress(req.progress);
                hub.handle_box(site, req)
            }),
    };
    PROGRESS.with(|p| *p.borrow_mut() = None);
    send(&mut &conn, &reply.unwrap_or_else(|e| error_reply(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::ErrorKind;

    /// A box's request line: a `Call` as the CLI sends it, unless it says what only the
    /// host may.
    #[test]
    fn what_a_box_may_ask() {
        let line = |call: Call| serde_json::to_string(&Request::new(call)).unwrap();
        let id = || "brisk-otter".to_string();
        let new = |backlog, site: Option<&str>| Call::New {
            repos: vec!["app".into()],
            title: None,
            brief: Some("b".into()),
            backlog,
            site: site.map(String::from),
            start: !backlog,
            agent: None,
            model: Some("m".into()),
            account: Some("work".into()),
        };
        let up = |site: Option<&str>| Call::Up {
            id: id(),
            site: site.map(String::from),
        };
        let drop = |force| Call::RepoDrop {
            id: None,
            repo: "app".into(),
            force,
        };
        let agent = Call::Agent {
            id: id(),
            agent: None,
            model: None,
            account: Some("work".into()),
            task: "t".into(),
        };
        let add = Call::RepoAdd {
            id: Some(id()),
            repo: "app".into(),
        };
        for call in [
            Call::Status { id: None },
            Call::Status { id: Some(id()) },
            Call::RepoLs,
            new(true, None),
            new(false, None),
            up(None),
            add,
            drop(false),
            agent,
            Call::Push { id: id() },
            Call::Pull { id: id() },
        ] {
            let l = line(call);
            assert!(parse_request::<BoxCall>(&l).is_ok(), "{l}");
        }
        let down = |force, done| Call::Down {
            id: id(),
            force,
            done,
        };
        let exec = Call::Where {
            id: id(),
            argv: vec!["sh".into()],
            no_start: false,
            tty: false,
        };
        for call in [
            new(false, Some("host")),
            new(true, Some("bento")),
            up(Some("bento")),
            drop(true),
            down(false, false),
            down(true, false),
            down(false, true),
            Call::Export { push: true },
            Call::Reconnect,
            exec,
            Call::Set {
                id: id(),
                key: "state".into(),
                value: "done".into(),
            },
        ] {
            let l = line(call);
            assert!(parse_request::<BoxCall>(&l).is_err(), "{l}");
        }
        let req: Request<BoxCall> = parse_request(&line(up(None))).unwrap();
        assert_eq!(req.call, BoxCall::Up { id: id() });
    }

    #[test]
    fn other_versions_are_refused() {
        let ok = format!("{{\"version\":{VERSION},\"call\":\"repo_ls\"}}\n");
        assert_eq!(parse_request::<Call>(&ok).unwrap().call, Call::RepoLs);
        for line in [
            "{\"call\":\"repo_ls\"}".to_string(),
            "{\"version\":6,\"call\":\"ls\"}".into(),
            format!("{{\"version\":{},\"call\":\"what\"}}", VERSION + 1),
        ] {
            let e = parse_request::<Call>(&line).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Refused, "{line}");
            assert!(e.to_string().contains("rebuild"), "{e}");
        }
        assert!(parse_request::<Call>("{").is_err());
    }
}
