//! The protocol between the stew CLI (on the host, or in a stew) and the hub daemon.
//!
//! JSON lines over a unix socket: the client sends one `Request` line and reads `Reply`
//! lines until it has its answer (with `progress`, `Reply::Progress` lines come first),
//! then closes. Nobody half-closes (a guest `SHUT_WR` can truncate buffered data on a
//! channel), so a message ends at its newline, never at EOF. Every request carries the
//! client's `VERSION`; the hub refuses any other. The CLI always sends a `Call`; a box's socket
//! reads the same line as a `BoxCall`, which has no words for what a box may not ask.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Bumped when a request or reply changes incompatibly.
pub const VERSION: u32 = 14;

/// The longest request line the daemon reads (a brief travels inside one).
pub const MAX_REQUEST: u64 = 4 << 20;

/// The longest brief `new` takes.
pub const MAX_BRIEF: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request<C = Call> {
    /// The client's protocol version: the hub answers only its own.
    pub version: u32,
    /// The stew the client runs in (from its `notes/` branch), if any: `from` for `new`,
    /// the stew `repo add`/`drop` mean without one named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stew: Option<String>,
    /// The client shows what the daemon is doing (its stderr is a terminal): `Reply::Progress`
    /// lines before the answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub progress: bool,
    #[serde(flatten)]
    pub call: C,
}

impl Request {
    pub fn new(call: Call) -> Self {
        Request {
            version: VERSION,
            stew: None,
            progress: false,
            call,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum Call {
    /// A new stew: an id and its notes branch, placed unless `backlog`.
    New {
        /// URLs, or names of repos a stew has used.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repos: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// `BRIEF.md`, in the first commit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brief: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        backlog: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<String>,
        /// An agent starts on the brief once it is placed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        start: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The claude account (`CLAUDE_ACCOUNT` in the env): never stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// Places a stew from its lock (one placed already: reconnects it).
    Up {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<String>,
    },
    /// Off its site, once everything is pushed and its sessions are exported (`force`
    /// skips the refusals); `done` sets its state to done with the last lock.
    Down {
        id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        done: bool,
    },
    /// Sets a key of a stew's `stew.yaml` (`state`, the only one).
    Set {
        id: String,
        key: String,
        value: String,
    },
    /// Pushes the branch each clone and `notes/` of an up stew is on.
    Push { id: String },
    /// Fetches, then fast-forwards, the branch each clone and `notes/` of an up stew is on.
    Pull { id: String },
    /// Clones a repo into a placed stew (`id` none: the caller's own).
    RepoAdd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        repo: String,
    },
    /// Takes a repo (its clone's name in the lock) out of a stew (`id` none: the caller's
    /// own); `force` drops a placed clone's unpushed work.
    RepoDrop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        repo: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// Starts an agent in a placed stew on `task`.
    Agent {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The claude account (`CLAUDE_ACCOUNT` in the env): never stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
        task: String,
    },
    /// The board: every stew by state with its placement (`id`: that one in full).
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// The repos stews have used, from their locks.
    RepoLs,
    /// Where a command runs for `exec` and `enter` (the client runs it itself).
    Where {
        id: String,
        /// Empty: an interactive shell (`enter`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_start: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tty: bool,
    },
    /// Exports every session on every site to the transcripts repo; commits daily, or at
    /// once with `push`.
    Export {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        push: bool,
    },
    /// Starts and connects every placed stew again; forgets machines of stews placed nowhere.
    Reconnect,
}

/// What a box may ask, on its site's socket: `Call` without what is the host's (`down`,
/// `set`, `export`, `where`, `reconnect`, any `site`, any `force`). The site is the socket's, so there is
/// no field for one; a request with anything else in it does not parse. `push` and `pull`
/// are of the caller's own stew only (`Hub::box_dispatch`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoxCall {
    New {
        #[serde(default)]
        repos: Vec<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        brief: Option<String>,
        #[serde(default)]
        backlog: bool,
        #[serde(default)]
        start: bool,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        account: Option<String>,
    },
    Up {
        id: String,
    },
    /// Its own stew only.
    Push {
        id: String,
    },
    Pull {
        id: String,
    },
    RepoAdd {
        #[serde(default)]
        id: Option<String>,
        repo: String,
    },
    RepoDrop {
        #[serde(default)]
        id: Option<String>,
        repo: String,
    },
    Agent {
        id: String,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        account: Option<String>,
        task: String,
    },
    Status {
        #[serde(default)]
        id: Option<String>,
    },
    RepoLs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// `new`: the stew exists (with `--start`, its agent runs at `agent`).
    Created {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        warnings: Vec<String>,
    },
    /// `agent`: it runs, at this address (`<id>/<name>`).
    Started {
        address: String,
        warnings: Vec<String>,
    },
    /// `status`: the board (one stew: a group with it alone), and the sites a stew can be
    /// placed on by their names (the default first, when there is one).
    Status {
        groups: Vec<Group>,
        #[serde(default)]
        sites: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_site: Option<String>,
        warnings: Vec<String>,
    },
    /// `repo ls`.
    Repos {
        repos: Vec<Repo>,
        warnings: Vec<String>,
    },
    /// `export`: a line per site (sessions, files written, or why it was skipped).
    Exported {
        lines: Vec<String>,
        warnings: Vec<String>,
    },
    /// `push`, `pull`: a line per repo; `failed` when one was rejected or failed.
    Synced {
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
        warnings: Vec<String>,
    },
    /// A command that has nothing else to say.
    Done {
        warnings: Vec<String>,
    },
    /// Run this (for `exec`/`enter`): argv, in `cwd` when set, with `env` added.
    Launch {
        argv: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<(String, String)>,
    },
    Error {
        kind: ErrorKind,
        message: String,
    },
    /// A step the daemon is on, before the answer (only when the request asked for them).
    Progress {
        line: String,
    },
}

/// The board's stews of one state, in the order every view shows them: the most recent
/// last commit first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub state: String,
    pub stews: Vec<Stew>,
}

/// A stew as status shows it: its `stew.yaml`, its lock, the last line of its log, and
/// where it is placed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stew {
    pub id: String,
    /// `backlog`, `active`, `done`, or what its `stew.yaml` says.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    /// The stews it needs that are not done.
    #[serde(default)]
    pub blocked: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Its `stew.yaml` does not read: why (its state is then `broken`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The site it is placed on: the one that lists a place of its id, by its full name
    /// (`<node>/<site>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// Placed: the site's word for it (bento: `up`, `down` while its box is stopped; host:
    /// `up`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    /// Placed, but not reachable now: why (`box stopped`, `not connected`, or hc's state
    /// and why). A placed stew is meant to run; `up` (or `reconnect`) brings it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// What a command of the hub is doing to it right now (`placing`, `taking down`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<String>,
    #[serde(default)]
    pub repos: Vec<LockEntry>,
    /// Up: each clone as it is now, then `notes/` (as `notes`), when its site answered
    /// (`scripts/repos.sh`, at most every `status::CLONES_TTL`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clones: Vec<RepoState>,
    /// The last line of its `LOG.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// Unix time of the last commit on its branch.
    pub updated: i64,
    #[serde(default)]
    pub agents: Vec<AgentInfo>,
    /// One stew in full: its `LOG.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// One stew in full: its URLs, while its box runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<Port>,
}

/// A repo some stew has used: its name (`owner/name` when two share the name) and remote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub name: String,
    pub remote: String,
}

/// A clone as `stew.lock` records it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LockEntry {
    /// Its dir in the stew.
    pub name: String,
    /// Its remote: origin, else its only one (none: it has neither).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The branch checked out (none: a detached HEAD).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit checked out (none: no commit yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// A clone (or `notes/`) of a stew that is up, as it is now: local only, never fetched.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepoState {
    /// Its dir in the stew (`notes`: its notes).
    pub name: String,
    /// The branch checked out, or the short commit when `detached` (empty: no commit yet).
    pub branch: String,
    #[serde(default)]
    pub detached: bool,
    /// Changed or untracked files.
    #[serde(default)]
    pub dirty: bool,
    /// Commits of HEAD not on its upstream's tracking ref; without one (or detached), on no
    /// remote ref.
    #[serde(default)]
    pub ahead: u32,
    /// Its branch's upstream (`origin/main`), if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// The URL of that upstream's remote, else origin's, else its only one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
}

/// An agent (a live terminal of the runtime) in a stew.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInfo {
    /// `<id>/<name>`, or `<id>/t<n>` for a terminal without a name.
    pub address: String,
    /// The program, as the runtime sees it (`claude`, `opencode`, `sh`).
    pub program: String,
    /// Its own word for what it does (OSC 7501: `working`, `idle`, `blocked`, …), else
    /// `running`.
    pub status: String,
}

/// A TCP port something listens on in a stew right now, and its URL (bento's proxy).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Port {
    pub port: u16,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// Something failed (exit 1).
    Fail,
    /// A safety check said no (exit 2).
    Refused,
}

/// Writes one message as a line.
pub fn send<T: Serialize>(w: &mut impl Write, msg: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    w.write_all(&line)?;
    w.flush()
}

/// Reads one message; `None` at EOF before any byte of it.
pub fn recv<T: DeserializeOwned>(r: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if !line.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed mid-message",
        ));
    }
    Ok(Some(serde_json::from_str(&line)?))
}

/// Sends `req` to the daemon at `socket` and returns its reply, handing each
/// `Reply::Progress` line to `progress` as it comes.
pub fn call_with(
    socket: &Path,
    req: &Request,
    mut progress: impl FnMut(&str),
) -> io::Result<Reply> {
    // the daemon reads at most MAX_REQUEST: say so here instead of a cut-off line there
    // (JSON escapes control characters, so a brief under MAX_BRIEF can still be too long)
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    if line.len() as u64 > MAX_REQUEST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the request is longer than {MAX_REQUEST} bytes (as JSON)"),
        ));
    }
    let stream = UnixStream::connect(socket)?;
    (&stream).write_all(&line)?;
    let mut r = BufReader::new(&stream);
    loop {
        match recv(&mut r)? {
            Some(Reply::Progress { line }) => progress(&line),
            Some(reply) => return Ok(reply),
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the daemon closed the connection without a reply",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_lines() {
        let req = Request::new(Call::Down {
            id: "brisk-otter".into(),
            force: false,
            done: false,
        });
        let mut buf = Vec::new();
        send(&mut buf, &req).unwrap();
        assert_eq!(
            buf,
            format!("{{\"version\":{VERSION},\"call\":\"down\",\"id\":\"brisk-otter\"}}\n")
                .as_bytes()
        );
        let back: Request = recv(&mut &buf[..]).unwrap().unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn partial_line_is_an_error() {
        let r: io::Result<Option<Request>> = recv(&mut &b"{\"call\":\"status\"}"[..]);
        assert!(r.is_err());
        let r: io::Result<Option<Request>> = recv(&mut &b""[..]);
        assert!(r.unwrap().is_none());
    }
}
