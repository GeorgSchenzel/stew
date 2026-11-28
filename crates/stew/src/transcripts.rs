//! The transcripts repo: raw session exports, `<id>/<agent>-<session>.json[l]` plus a
//! `.meta.json` (agent, version, stew, dir, dates), and `unassigned/…` for sessions that ran
//! under no stew's root. Only the hub has a checkout (`~/.local/share/stew/transcripts`); it
//! is never cloned into a stew.
//!
//! Export is stew's code run on a site, outside every stew, through the driver's
//! `exec_site` (`scripts/export.sh`): one pass per site over every session there (in a box,
//! every one in its HOME; on a host, those that ran in the site's dir), each filed under the
//! stew whose root it ran under. Two steps: `list` names the sessions (claude's jsonl files
//! with their sha256, opencode's `session list`), the hub picks the ones that changed since
//! the last export (claude: the sha256; opencode: its `updated` time), and `send` returns only
//! those. Files are rewritten only when their bytes change. Commits come daily (the hourly
//! timer) or at once (`down`, `export --push`), so a growing session is one new version a
//! day.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::driver::{Driver, Output};
use crate::error::{Result, fail};
use crate::git::{git, git_ok, git_transfer, git_with};
use crate::inspect::sh;

pub const EXPORT: &str = include_str!("scripts/export.sh");

/// Where sessions that ran under no stew's root are filed.
pub const UNASSIGNED: &str = "unassigned";

/// How long listing a site's sessions may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long sending them may take.
const SEND_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// A timer run commits when the last commit is at least this old.
const DAILY: i64 = 24 * 60 * 60;
/// The branch the hub writes.
const BRANCH: &str = "main";
const IDENTITY: (&str, &str) = ("stew", "stew@localhost");

/// A session's metadata, next to it as `<agent>-<session>.meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The stew it ran in, or `unassigned`.
    pub stew: String,
    pub session: String,
    /// Where it ran: relative to the stew's root (`.`: the root); unassigned, as it is.
    pub dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    /// claude: the jsonl's sha256 as listed (what tells a changed session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// claude: a sub-agent of `session`, by its file's name (`agent-<id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

/// Something the export could not do, and the stew whose sessions it concerns (`None`:
/// it can't be told).
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub stew: Option<String>,
    pub text: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// What one site's export did.
#[derive(Debug, Default)]
pub struct Report {
    /// Sessions found.
    pub sessions: usize,
    /// Content or metadata files written (changed or new).
    pub written: usize,
    /// What could not be listed or sent: the export is incomplete.
    pub problems: Vec<Problem>,
}

pub enum Exported {
    /// Nothing runs on the site (`no_start` and its box is stopped, no box, no base dir).
    NotRunning,
    Done(Report),
}

/// A record of the script's output: a line's tab-separated fields, with the bytes that
/// follow it for the blob tags (`O`, `F`).
#[derive(Debug, PartialEq)]
enum Rec {
    Line(Vec<String>),
    Blob(Vec<String>, Vec<u8>),
}

/// Parses the script's output. It must end with `DONE` and hold nothing after it.
fn records(out: &[u8]) -> Result<Vec<Rec>> {
    let mut recs = Vec::new();
    let mut at = 0;
    loop {
        let Some(len) = out[at..].iter().position(|&b| b == b'\n') else {
            return Err(fail!("the export's output ends early (no DONE)"));
        };
        let line = String::from_utf8_lossy(&out[at..at + len]).into_owned();
        at += len + 1;
        if line == "DONE" {
            if at != out.len() {
                return Err(fail!("unexpected output after the export's end"));
            }
            return Ok(recs);
        }
        let mut fields: Vec<String> = line.split('\t').map(String::from).collect();
        match fields[0].as_str() {
            "O" | "F" => {
                let n: usize = fields
                    .pop()
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| fail!("bad export record: {line}"))?;
                if out.len() < at + n + 1 || out[at + n] != b'\n' {
                    return Err(fail!("an export record is cut short: {line}"));
                }
                recs.push(Rec::Blob(fields, out[at..at + n].to_vec()));
                at += n + 1;
            }
            "R" | "C" | "V" | "E" | "N" => recs.push(Rec::Line(fields)),
            _ => return Err(fail!("unexpected export output: {line}")),
        }
    }
}

/// A session id as it may name a file.
fn session_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `dir` relative to `root` when it is the root or below it.
fn under(root: &str, dir: &str) -> Option<String> {
    if dir == root {
        return Some(".".into());
    }
    let rest = dir.strip_prefix(root)?.strip_prefix('/')?;
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() {
        Some(".".into())
    } else {
        Some(rest.to_string())
    }
}

/// A unix time in milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let day = secs.rem_euclid(86_400);
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}Z",
        crate::id::date(secs),
        day / 3600,
        day % 3600 / 60,
        day % 60,
        ms.rem_euclid(1000)
    )
}

/// claude's jsonl: its version (the last one named) and first and last timestamps.
fn claude_facts(content: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    let (mut version, mut first, mut last) = (None, None, None);
    for line in content.split(|&b| b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(s) = v.get("version").and_then(Value::as_str) {
            version = Some(s.to_string());
        }
        if let Some(s) = v.get("timestamp").and_then(Value::as_str) {
            if first.is_none() {
                first = Some(s.to_string());
            }
            last = Some(s.to_string());
        }
    }
    (version, first, last)
}

/// A time from opencode's session list: milliseconds (a number), or a string as it is.
fn oc_time(v: &Value, key: &str) -> Option<String> {
    let t = v
        .get(key)
        .or_else(|| v.get("time").and_then(|t| t.get(key)))?;
    match t {
        Value::Number(n) => n.as_i64().map(iso),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Where a session goes: the stew it ran in (or `unassigned`), the folder of the checkout its
/// files go in (`<id>`, or `unassigned/<machine>/<project>`), and where it ran (relative to
/// the stew's root; unassigned, as it is).
#[derive(Debug, Clone, PartialEq)]
pub struct Filed {
    pub stew: String,
    pub folder: String,
    pub dir: String,
}

/// A dir as claude names its project dirs: every non-alphanumeric a dash.
fn project_of(dir: &str) -> String {
    dir.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// A site's filing of a session by the dir it ran in: under `base/<id>` that stew; else
/// unassigned under `machine` (the site's name) and its project (claude's project dir, or
/// the dir's), anywhere with `all` (a box, whose every session is the site's), else only
/// under `base` (a host site: the rest of the host is not the site's).
fn site_filing(
    base: &str,
    dir: &str,
    all: bool,
    machine: &str,
    project: Option<&str>,
) -> Option<Filed> {
    let unassigned = || unassigned(machine, dir, project);
    let Some(rest) = under(base, dir) else {
        return all.then(unassigned);
    };
    let (first, inner) = rest.split_once('/').unwrap_or((&rest, "."));
    if first == "." || crate::id::check(first).is_err() {
        return Some(unassigned());
    }
    Some(Filed {
        stew: first.to_string(),
        folder: first.to_string(),
        dir: inner.to_string(),
    })
}

/// A session that ran in no stew: `unassigned/<machine>/<project>`.
fn unassigned(machine: &str, dir: &str, project: Option<&str>) -> Filed {
    Filed {
        stew: UNASSIGNED.into(),
        folder: format!(
            "{UNASSIGNED}/{machine}/{}",
            project.map_or_else(|| project_of(dir), String::from)
        ),
        dir: dir.to_string(),
    }
}

/// How a pass files a session: by the base it ran in, the session's dir and its project.
type Filing<'a> = dyn Fn(&str, &str, Option<&str>) -> Option<Filed> + 'a;

/// How a pass runs the script: argv, stdin, timeout.
type Runner<'a> = dyn Fn(&[String], Option<&[u8]>, Duration) -> Result<Option<Output>> + 'a;

/// An opencode session found in a list.
struct OcSession {
    /// The dir its list ran in (what `send` runs export in).
    ran: String,
    folder: String,
    meta: Meta,
}

/// A claude session (or a sub-agent's) found by `list`.
struct ClaudeSession {
    file: String,
    folder: String,
    /// Its name in its folder, without the extension: `claude-<session>`, or
    /// `claude-<session>/subagents/<agent>` for a sub-agent.
    key: String,
    meta: Meta,
}

/// A claude file's project dir, session, sub-agent and key: `<project>/<session>.jsonl`,
/// or `<project>/<session>/subagents/<agent>.jsonl`; `None` for a name that can't be a
/// file's.
fn claude_key(file: &str) -> Option<(String, String, Option<String>, String)> {
    let p = Path::new(file);
    let stem = p.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let parent = p.parent()?;
    let (project, session, sub) = if parent.file_name()?.to_str()? == "subagents" {
        let session_dir = parent.parent()?;
        let session = session_dir.file_name()?.to_str()?;
        (session_dir.parent()?, session, Some(stem))
    } else {
        (parent, stem, None)
    };
    let project = project.file_name()?.to_str()?;
    // claude's project dirs are long dirs encoded: any name a file may have
    let project_ok = !project.is_empty() && project.len() <= 255 && !project.starts_with('.');
    if !session_ok(session) || !sub.is_none_or(session_ok) || !project_ok {
        return None;
    }
    let key = match sub {
        Some(a) => format!("claude-{session}/subagents/{a}"),
        None => format!("claude-{session}"),
    };
    Some((
        project.to_string(),
        session.to_string(),
        sub.map(String::from),
        key,
    ))
}

pub struct Transcripts {
    pub dir: PathBuf,
    pub remote: String,
}

impl Transcripts {
    pub fn new(dir: PathBuf, remote: String) -> Self {
        Transcripts { dir, remote }
    }

    /// The checkout, made on first use (fetching what the remote has, if it can be
    /// reached); pointed at the configured remote.
    pub fn ensure(&self, warnings: &mut Vec<String>) -> Result<()> {
        if !self.dir.join(".git").is_dir() {
            fs::create_dir_all(&self.dir)?;
            git(&self.dir, ["init", "--quiet"])?;
            git(
                &self.dir,
                ["symbolic-ref", "HEAD", &format!("refs/heads/{BRANCH}")],
            )?;
            git(&self.dir, ["remote", "add", "origin", &self.remote])?;
            match git_transfer(&self.dir, ["fetch", "--quiet", "origin"]) {
                Ok(_) => {
                    let theirs = format!("refs/remotes/origin/{BRANCH}");
                    if git_ok(&self.dir, ["rev-parse", "--verify", "--quiet", &theirs]) {
                        git(&self.dir, ["reset", "--quiet", "--hard", &theirs])?;
                    }
                }
                Err(e) => warnings.push(format!(
                    "cannot fetch the transcripts repo: {e} (pushed later)"
                )),
            }
        } else if git(&self.dir, ["config", "--get", "remote.origin.url"])? != self.remote {
            git(&self.dir, ["remote", "set-url", "origin", &self.remote])?;
        }
        Ok(())
    }

    fn path(&self, id: &str, name: &str) -> PathBuf {
        self.dir.join(id).join(name)
    }

    fn meta(&self, id: &str, key: &str) -> Option<Meta> {
        let text = fs::read(self.path(id, &format!("{key}.meta.json"))).ok()?;
        serde_json::from_slice(&text).ok()
    }

    /// Writes `content` to `<id>/<name>` (`name` may have dirs) unless it is there already;
    /// true when written.
    fn put(&self, id: &str, name: &str, content: &[u8]) -> Result<bool> {
        let path = self.path(id, name);
        if fs::read(&path).is_ok_and(|old| old == content) {
            return Ok(false);
        }
        let dir = path.parent().ok_or_else(|| fail!("bad transcript path"))?;
        fs::create_dir_all(dir)?;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let tmp = dir.join(format!(".{file}.tmp"));
        fs::write(&tmp, content)?;
        fs::rename(&tmp, &path)?;
        Ok(true)
    }

    fn put_meta(&self, id: &str, key: &str, meta: &Meta) -> Result<bool> {
        let mut text = serde_json::to_vec_pretty(meta).expect("Meta serializes");
        text.push(b'\n');
        self.put(id, &format!("{key}.meta.json"), &text)
    }

    /// Commits what changed: with `now` always, else only when the last commit is a day old
    /// (or there is none). True when it committed.
    pub fn commit(&self, now: bool, today: &str) -> Result<bool> {
        if git(
            &self.dir,
            ["status", "--porcelain", "--untracked-files=all"],
        )?
        .is_empty()
        {
            return Ok(false);
        }
        if !now {
            let last = git(&self.dir, ["log", "-1", "--format=%ct"])
                .ok()
                .and_then(|t| t.parse::<i64>().ok());
            let clock = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            if last.is_some_and(|l| clock - l < DAILY) {
                return Ok(false);
            }
        }
        git(&self.dir, ["add", "--all"])?;
        let env = self.identity();
        git_with(
            &self.dir,
            ["commit", "--quiet", "-m", &format!("sessions {today}")],
            &env,
            None,
        )?;
        Ok(true)
    }

    fn identity(&self) -> Vec<(&'static str, &'static str)> {
        let mut env = Vec::new();
        if !git_ok(&self.dir, ["config", "user.name"]) {
            env.extend([
                ("GIT_AUTHOR_NAME", IDENTITY.0),
                ("GIT_COMMITTER_NAME", IDENTITY.0),
            ]);
        }
        if !git_ok(&self.dir, ["config", "user.email"]) {
            env.extend([
                ("GIT_AUTHOR_EMAIL", IDENTITY.1),
                ("GIT_COMMITTER_EMAIL", IDENTITY.1),
            ]);
        }
        env
    }

    /// Pushes local commits the remote lacks (after a rebase on what it has). Nothing to
    /// push: no network. True when it pushed.
    pub fn push(&self) -> Result<bool> {
        if !git_ok(&self.dir, ["rev-parse", "--verify", "--quiet", "HEAD"]) {
            return Ok(false);
        }
        let theirs = format!("refs/remotes/origin/{BRANCH}");
        let known = git_ok(&self.dir, ["rev-parse", "--verify", "--quiet", &theirs]);
        if known
            && git(
                &self.dir,
                ["rev-list", "--count", &format!("{theirs}..HEAD")],
            )? == "0"
        {
            return Ok(false);
        }
        git_transfer(&self.dir, ["fetch", "--quiet", "origin"])
            .map_err(|e| fail!("cannot fetch the transcripts repo: {e}"))?;
        if git_ok(&self.dir, ["rev-parse", "--verify", "--quiet", &theirs])
            && !git_ok(&self.dir, ["merge-base", "--is-ancestor", &theirs, "HEAD"])
        {
            let env = self.identity();
            if let Err(e) = git_with(&self.dir, ["rebase", "--quiet", &theirs], &env, None) {
                let _ = git(&self.dir, ["rebase", "--abort"]);
                return Err(fail!("the transcripts repo has diverged: {e}"));
            }
        }
        git_transfer(
            &self.dir,
            [
                "push",
                "--quiet",
                "origin",
                &format!("HEAD:refs/heads/{BRANCH}"),
            ],
        )
        .map_err(|e| fail!("cannot push the transcripts repo: {e}"))?;
        Ok(true)
    }
}

/// Exports a site's sessions into the checkout (unassigned ones under `machine`, the
/// site's name). The script runs on the site (`no_start`: not if it is stopped); `lock`
/// guards the checkout while files are written.
pub fn export(
    tr: &Transcripts,
    lock: &std::sync::Mutex<()>,
    driver: &dyn Driver,
    machine: &str,
    no_start: bool,
) -> Result<Exported> {
    let all = driver.sandbox();
    let scope = if all { "all" } else { "base" };
    let run = |argv: &[String], stdin: Option<&[u8]>, timeout: Duration| {
        driver.exec_site(argv, stdin, no_start, Some(timeout))
    };
    let filing = |base: &str, dir: &str, project: Option<&str>| {
        site_filing(base, dir, all, machine, project)
    };
    pass(tr, lock, &run, &["list", scope], &filing)
}

/// The host pass: every claude session of the host's claude config `dirs` (each `projects`
/// dir read once, however many configs share it through a link), read here, never
/// written. One that ran in a host site's dir (`sites`: name, dir) is filed as that site's
/// pass files it (under its stew: never twice); the rest under `unassigned/<machine>/`.
pub fn export_host(
    tr: &Transcripts,
    lock: &std::sync::Mutex<()>,
    dirs: &[PathBuf],
    machine: &str,
    sites: &[(String, String)],
) -> Result<Report> {
    let run = |argv: &[String], stdin: Option<&[u8]>, timeout: Duration| {
        let launch = crate::driver::Launch {
            argv: argv.to_vec(),
            cwd: Some(PathBuf::from("/")),
            env: vec![],
        };
        let (code, stdout, stderr) = crate::driver::run(&launch, stdin, Some(timeout))?;
        Ok(Some(Output {
            code,
            stdout,
            stderr,
        }))
    };
    let filing = |_: &str, dir: &str, project: Option<&str>| {
        for (site, base) in sites {
            if under(base, dir).is_some() {
                return site_filing(base, dir, false, site, project);
            }
        }
        Some(unassigned(machine, dir, project))
    };
    let mut seen = BTreeSet::new();
    let mut report = Report::default();
    for d in dirs {
        // the link that `projects` itself may be is followed, none below it
        let Ok(projects) = d.join("projects").canonicalize() else {
            report.problems.push(Problem {
                stew: None,
                text: format!("{}: no projects/ dir", d.display()),
            });
            continue;
        };
        if !seen.insert(projects.clone()) {
            continue;
        }
        let projects = projects.to_string_lossy().into_owned();
        if let Exported::Done(r) = pass(tr, lock, &run, &["list", "claude", &projects], &filing)? {
            report.sessions += r.sessions;
            report.written += r.written;
            report.problems.extend(r.problems);
        }
    }
    Ok(report)
}

/// One pass of the export script: `list` (with `list_args`), what changed, `send`.
fn pass(
    tr: &Transcripts,
    lock: &std::sync::Mutex<()>,
    run: &Runner,
    list_args: &[&str],
    filing: &Filing,
) -> Result<Exported> {
    // whose problems about a dir are: its stew's (`None`: no dir named)
    let concerns = |base: &str, dir: &str| -> Option<String> {
        (!dir.is_empty())
            .then(|| filing(base, dir, None).map_or(UNASSIGNED.to_string(), |f| f.stew))
    };
    let Some(out) = run(&sh(EXPORT, list_args), None, LIST_TIMEOUT)? else {
        return Ok(Exported::NotRunning);
    };
    if !out.ok() {
        return Err(fail!("listing its sessions failed: {}", out.reason()));
    }
    let mut report = Report::default();
    let mut base = None;
    let mut oc_version = None;
    let mut claude: Vec<ClaudeSession> = Vec::new();
    let mut lists: Vec<(String, Vec<u8>)> = Vec::new();
    for rec in records(&out.stdout)? {
        match rec {
            Rec::Line(f) => match f[0].as_str() {
                "R" if f.len() == 2 => base = Some(f[1].clone()),
                "V" if f.len() == 3 && f[1] == "opencode" => {
                    oc_version = Some(f[2].trim().to_string()).filter(|v| !v.is_empty())
                }
                "C" if f.len() == 4 => {
                    let base = base.as_deref().unwrap_or("/");
                    let file = &f[1];
                    let Some((project, session, subagent, key)) = claude_key(file) else {
                        report.problems.push(Problem {
                            stew: concerns(base, &f[3]),
                            text: format!("claude session {file}: a bad name"),
                        });
                        continue;
                    };
                    let Some(filed) = filing(base, &f[3], Some(&project)) else {
                        continue;
                    };
                    claude.push(ClaudeSession {
                        file: file.clone(),
                        folder: filed.folder,
                        key,
                        meta: Meta {
                            agent: "claude".into(),
                            version: None,
                            stew: filed.stew,
                            session,
                            dir: filed.dir,
                            created: None,
                            updated: None,
                            sha256: Some(f[2].clone()),
                            subagent,
                        },
                    });
                }
                "E" if f.len() >= 3 => report.problems.push(Problem {
                    stew: concerns(base.as_deref().unwrap_or("/"), &f[1]),
                    text: f[2..].join(" "),
                }),
                _ => return Err(fail!("bad export line: {}", f.join("\t"))),
            },
            Rec::Blob(f, bytes) if f[0] == "O" && f.len() == 2 => lists.push((f[1].clone(), bytes)),
            Rec::Blob(f, _) => return Err(fail!("bad export record: {}", f.join("\t"))),
        }
    }
    let base = base.ok_or_else(|| fail!("the export named no base"))?;

    // opencode's sessions, each once (a list names every session of its project)
    let mut oc: BTreeMap<String, OcSession> = BTreeMap::new();
    for (ran, bytes) in lists {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let list: Vec<Value> = match serde_json::from_slice(&bytes) {
            Ok(Value::Array(a)) => a,
            _ => {
                report.problems.push(Problem {
                    stew: concerns(&base, &format!("{base}/{ran}")),
                    text: format!(
                        "opencode session list in {ran}: not a JSON list: {}",
                        String::from_utf8_lossy(&bytes[..bytes.len().min(120)]).trim()
                    ),
                });
                continue;
            }
        };
        for s in list {
            let dir = s.get("directory").and_then(Value::as_str).unwrap_or("");
            let Some(sid) = s.get("id").and_then(Value::as_str) else {
                report.problems.push(Problem {
                    stew: concerns(&base, &format!("{base}/{ran}")),
                    text: format!("opencode session list in {ran}: a session without id"),
                });
                continue;
            };
            if !session_ok(sid) {
                report.problems.push(Problem {
                    stew: concerns(&base, dir),
                    text: format!("opencode session {sid}: a bad id"),
                });
                continue;
            }
            let Some(filed) = filing(&base, dir, None) else {
                continue;
            };
            oc.entry(sid.to_string()).or_insert(OcSession {
                ran: ran.clone(),
                folder: filed.folder,
                meta: Meta {
                    agent: "opencode".into(),
                    version: oc_version.clone(),
                    stew: filed.stew,
                    session: sid.to_string(),
                    dir: filed.dir,
                    created: oc_time(&s, "created"),
                    updated: oc_time(&s, "updated"),
                    sha256: None,
                    subagent: None,
                },
            });
        }
    }
    report.sessions = claude.len() + oc.len();

    // what changed since the last export
    let mut wanted = String::new();
    let mut by_file: BTreeMap<String, (String, String, Meta)> = BTreeMap::new();
    for c in claude {
        let had = tr.meta(&c.folder, &c.key);
        let content = tr.path(&c.folder, &format!("{}.jsonl", c.key));
        if had.as_ref().and_then(|m| m.sha256.as_ref()) == c.meta.sha256.as_ref()
            && content.is_file()
        {
            continue;
        }
        wanted.push_str(&format!("C\t{}\n", c.file));
        by_file.insert(c.file, (c.folder, c.key, c.meta));
    }
    let mut by_id: BTreeMap<String, (String, Meta)> = BTreeMap::new();
    for (sid, s) in oc {
        let key = format!("opencode-{sid}");
        let had = tr.meta(&s.folder, &key);
        let content = tr.path(&s.folder, &format!("{key}.json"));
        if had.as_ref() == Some(&s.meta) && content.is_file() {
            continue;
        }
        wanted.push_str(&format!("O\t{}\t{sid}\n", s.ran));
        by_id.insert(sid, (s.folder, s.meta));
    }
    if wanted.is_empty() {
        return Ok(Exported::Done(report));
    }

    let stew_of = |key: &str| {
        by_file
            .get(key)
            .map(|(_, _, m)| m.stew.clone())
            .or_else(|| by_id.get(key).map(|(_, m)| m.stew.clone()))
    };
    let out = run(
        &sh(EXPORT, &["send"]),
        Some(wanted.as_bytes()),
        SEND_TIMEOUT,
    )?
    .ok_or_else(|| fail!("sending its sessions failed: the site stopped meanwhile"))?;
    if !out.ok() {
        return Err(fail!("sending its sessions failed: {}", out.reason()));
    }
    let recs = records(&out.stdout)?;
    let _lock = lock.lock().unwrap_or_else(|p| p.into_inner());
    // what was sent, or said not to be
    let mut answered = BTreeSet::new();
    for rec in recs {
        match rec {
            Rec::Line(f) if f[0] == "E" && f.len() >= 3 => report.problems.push(Problem {
                stew: concerns(&base, &f[1]),
                text: f[2..].join(" "),
            }),
            Rec::Line(f) if f[0] == "N" && f.len() == 3 => {
                report.problems.push(Problem {
                    stew: stew_of(&f[1]),
                    text: format!("{} not sent: {}", f[1], f[2]),
                });
                answered.insert(f[1].clone());
            }
            Rec::Blob(f, bytes) if f.len() == 3 && f[0] == "F" && f[1] == "C" => {
                let Some((folder, key, mut meta)) = by_file.get(&f[2]).cloned() else {
                    return Err(fail!("the export sent {}, which was not asked for", f[2]));
                };
                let (version, created, updated) = claude_facts(&bytes);
                meta.version = version;
                meta.created = created;
                meta.updated = updated;
                report.written += usize::from(tr.put(&folder, &format!("{key}.jsonl"), &bytes)?);
                report.written += usize::from(tr.put_meta(&folder, &key, &meta)?);
                answered.insert(f[2].clone());
            }
            // a sub-agent's own meta from claude, beside our metadata
            Rec::Blob(f, bytes) if f.len() == 3 && f[0] == "F" && f[1] == "M" => {
                let Some((folder, key, _)) = by_file.get(&f[2]) else {
                    return Err(fail!("the export sent {}, which was not asked for", f[2]));
                };
                report.written +=
                    usize::from(tr.put(folder, &format!("{key}.claude-meta.json"), &bytes)?);
            }
            Rec::Blob(f, bytes) if f.len() == 3 && f[0] == "F" && f[1] == "O" => {
                let Some((folder, meta)) = by_id.get(&f[2]) else {
                    return Err(fail!(
                        "the export sent opencode session {}, which was not asked for",
                        f[2]
                    ));
                };
                answered.insert(f[2].clone());
                if serde_json::from_slice::<Value>(&bytes).is_err() {
                    report.problems.push(Problem {
                        stew: Some(meta.stew.clone()),
                        text: format!("opencode session export {}: not JSON", f[2]),
                    });
                    continue;
                }
                let key = format!("opencode-{}", meta.session);
                report.written += usize::from(tr.put(folder, &format!("{key}.json"), &bytes)?);
                report.written += usize::from(tr.put_meta(folder, &key, meta)?);
            }
            _ => return Err(fail!("bad export record from send")),
        }
    }
    for missing in by_file.keys().chain(by_id.keys()) {
        if !answered.contains(missing) {
            report.problems.push(Problem {
                stew: stew_of(missing),
                text: format!("{missing} was not sent"),
            });
        }
    }
    Ok(Exported::Done(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records() {
        let out = b"R\t/w\nO\t.\t3\n[1]\nC\t/h/a.jsonl\tab\t/w\nF\tC\t/h/a.jsonl\t2\n{}\nN\tses_1\tgone\nDONE\n";
        let r = records(out).unwrap();
        assert_eq!(r.len(), 5);
        assert_eq!(
            r[4],
            Rec::Line(vec!["N".into(), "ses_1".into(), "gone".into()])
        );
        assert_eq!(
            r[1],
            Rec::Blob(vec!["O".into(), ".".into()], b"[1]".to_vec())
        );
        assert_eq!(
            r[3],
            Rec::Blob(
                vec!["F".into(), "C".into(), "/h/a.jsonl".into()],
                b"{}".to_vec()
            )
        );
        // a blob may hold newlines and DONE lines
        let r = records(b"O\t.\t6\nDONE\n\n\nDONE\n").unwrap();
        assert_eq!(
            r[0],
            Rec::Blob(vec!["O".into(), ".".into()], b"DONE\n\n".to_vec())
        );
        for bad in [
            &b""[..],
            b"R\t/w\n",
            b"DONE\nx\n",
            b"O\t.\t9\n[1]\nDONE\n",
            b"O\t.\t1\n[1]\nDONE\n",
            b"O\t.\tx\n[\nDONE\n",
            b"what\nDONE\n",
        ] {
            assert!(records(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn sessions_are_filed_by_root() {
        let f =
            |dir, all| site_filing("/w", dir, all, "box", None).map(|f| (f.stew, f.folder, f.dir));
        let t = |a: &str, b: &str, c: &str| Some((a.to_string(), b.to_string(), c.to_string()));
        assert_eq!(
            f("/w/brisk-otter", false),
            t("brisk-otter", "brisk-otter", ".")
        );
        assert_eq!(
            f("/w/brisk-otter/app/src", true),
            t("brisk-otter", "brisk-otter", "app/src")
        );
        assert_eq!(f("/w", false), t(UNASSIGNED, "unassigned/box/-w", "/w"));
        assert_eq!(
            f("/w/Not_An_Id/x", false),
            t(
                UNASSIGNED,
                "unassigned/box/-w-Not-An-Id-x",
                "/w/Not_An_Id/x"
            )
        );
        // outside the site's dir: a box's, never a host site's
        assert_eq!(
            f("/home/me", true),
            t(UNASSIGNED, "unassigned/box/-home-me", "/home/me")
        );
        assert_eq!(f("/home/me", false), None);
        assert_eq!(f("/wx/a-b", false), None);
        // claude's own project dir names the folder when there is one
        let g = site_filing("/w", "/x", true, "box", Some("-x"));
        assert_eq!(g.unwrap().folder, "unassigned/box/-x");
    }

    #[test]
    fn names_dirs_and_times() {
        assert!(session_ok("ses_3a8f"));
        assert!(session_ok("0b8d5a1c-1f2e-4c1e-9c1f-2a3b4c5d6e7f"));
        for bad in ["", ".x", "a/b", "..", "a b", &"x".repeat(129)] {
            assert!(!session_ok(bad), "{bad}");
        }
        assert_eq!(under("/w", "/w").as_deref(), Some("."));
        assert_eq!(under("/w", "/w/a/b").as_deref(), Some("a/b"));
        assert_eq!(under("/w", "/w/").as_deref(), Some("."));
        assert_eq!(under("/w", "/wx"), None);
        assert_eq!(under("/w", "/"), None);
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_763_164_800_123), "2025-11-15T00:00:00.123Z");
        assert_eq!(iso(1_763_208_245_007), "2025-11-15T12:04:05.007Z");
        let v: Value = serde_json::from_str(r#"{"time":{"created":0,"updated":"x"}}"#).unwrap();
        assert_eq!(
            oc_time(&v, "created").as_deref(),
            Some("1970-01-01T00:00:00.000Z")
        );
        assert_eq!(oc_time(&v, "updated").as_deref(), Some("x"));
        let (v, a, b) = claude_facts(
            b"{\"type\":\"summary\"}\nnot json\n{\"version\":\"1\",\"timestamp\":\"t1\"}\n{\"version\":\"2\",\"timestamp\":\"t2\"}\n",
        );
        assert_eq!(
            (v.as_deref(), a.as_deref(), b.as_deref()),
            (Some("2"), Some("t1"), Some("t2"))
        );
    }
}
