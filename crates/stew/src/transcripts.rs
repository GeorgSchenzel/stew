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
//! those. Commits come daily (the hourly timer) or at once (`down`, `export --push`), so a
//! growing session is one new version a day.
//!
//! claude's jsonl is stored stripped (`strip_claude`): without the copies claude keeps of
//! what it sent and got (`api-request-blob` lines, `toolUseResult`) and without the data of
//! images and documents, but those pasted into a user's own message. claude only appends to
//! it, so a changed one is sent from where the stored part ends (`Meta::size`) and appended
//! to it, after the stored file's first `Meta::stored_size` bytes (more there are an append
//! cut short: dropped).
//!
//! `send`'s output is read as it comes and written as it is read, a claude jsonl a line at
//! a time: neither side holds a session in memory, and what was written before a pass
//! failed stays written.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::driver::{Driver, Output, StdoutReader};
use crate::error::{Result, fail};
use crate::git::{git, git_ok, git_transfer, git_with};
use crate::inspect::sh;

pub const EXPORT: &str = include_str!("scripts/export.sh");

/// Where sessions that ran under no stew's root are filed.
pub const UNASSIGNED: &str = "unassigned";

/// How long the script may send nothing (it is stopped then); listing or sending may take
/// as long as bytes keep coming.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// A timer run commits when the last commit is at least this old.
const DAILY: i64 = 24 * 60 * 60;
/// The branch the hub writes.
const BRANCH: &str = "main";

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
    /// claude: the source jsonl's sha256 as listed (what tells a changed session), not the
    /// stored one's (stored stripped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// claude: a sub-agent of `session`, by its file's name (`agent-<id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    /// claude: the source's bytes stored (whole lines): the next export sends what follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// claude: the stored (stripped) file's length when this was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_size: Option<u64>,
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

/// A record of the script's output: a line's tab-separated fields; for the blob tags (`O`,
/// `F`) the byte count that ends their line, as many bytes and a newline following it,
/// read before the next record.
#[derive(Debug, PartialEq)]
enum Rec {
    Line(Vec<String>),
    Blob(Vec<String>, u64),
}

/// The script's next record; `None` at its end, `DONE`, which nothing may follow.
fn next_rec(r: &mut dyn BufRead) -> Result<Option<Rec>> {
    let mut line = Vec::new();
    r.read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err(fail!("the export's output ends early (no DONE)"));
    }
    let line = String::from_utf8_lossy(&line).into_owned();
    if line == "DONE" {
        if !r.fill_buf()?.is_empty() {
            return Err(fail!("unexpected output after the export's end"));
        }
        return Ok(None);
    }
    let mut fields: Vec<String> = line.split('\t').map(String::from).collect();
    match fields[0].as_str() {
        "O" | "F" => {
            let n = fields
                .pop()
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| fail!("bad export record: {line}"))?;
            Ok(Some(Rec::Blob(fields, n)))
        }
        "R" | "C" | "V" | "E" | "N" => Ok(Some(Rec::Line(fields))),
        _ => Err(fail!("unexpected export output: {line}")),
    }
}

/// The newline that ends a blob.
fn blob_end(r: &mut dyn BufRead) -> Result<()> {
    let mut nl = [0];
    match r.read_exact(&mut nl) {
        Ok(()) if nl == *b"\n" => Ok(()),
        _ => Err(fail!("an export record is cut short")),
    }
}

/// A blob's `n` bytes, in memory (small ones: lists, a sub-agent's meta).
fn read_blob(r: &mut dyn BufRead, n: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Read::take(&mut *r, n).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != n {
        return Err(fail!("an export record is cut short"));
    }
    blob_end(r)?;
    Ok(bytes)
}

/// A record's fields, and its blob's bytes in memory.
type Held = (Vec<String>, Option<Vec<u8>>);

/// Every record, each blob's bytes in memory (`list`'s output).
fn read_all(r: &mut dyn BufRead) -> Result<Vec<Held>> {
    let mut recs = Vec::new();
    while let Some(rec) = next_rec(r)? {
        recs.push(match rec {
            Rec::Line(f) => (f, None),
            Rec::Blob(f, n) => (f, Some(read_blob(r, n)?)),
        });
    }
    Ok(recs)
}

/// A run's outcome: what failed, the reading of its output or the command.
fn ran(what: &str, out: &Output, read: Result<()>) -> Result<()> {
    match (out.ok(), read) {
        (true, Ok(())) => Ok(()),
        (true, Err(e)) => Err(fail!("{what} failed: {e}")),
        (false, Ok(())) => Err(fail!("{what} failed: {}", out.reason())),
        (false, Err(e)) => Err(fail!("{what} failed: {e}; {}", out.reason())),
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

/// What claude's jsonl tells of itself, read a line at a time: its version (the last one
/// named) and first and last timestamps.
#[derive(Debug, Default, PartialEq)]
struct Facts {
    version: Option<String>,
    created: Option<String>,
    updated: Option<String>,
}

impl Facts {
    fn add(&mut self, line: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if let Some(s) = v.get("version").and_then(Value::as_str) {
            self.version = Some(s.to_string());
        }
        if let Some(s) = v.get("timestamp").and_then(Value::as_str) {
            if self.created.is_none() {
                self.created = Some(s.to_string());
            }
            self.updated = Some(s.to_string());
        }
    }
}

/// A JSON value with its objects' keys in order (serde_json's `Value` sorts them).
enum Node {
    Obj(Vec<(String, Node)>),
    Arr(Vec<Node>),
    Leaf(Value),
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Node;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E>(self, b: bool) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(b.into()))
            }
            fn visit_i64<E>(self, n: i64) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(n.into()))
            }
            fn visit_u64<E>(self, n: u64) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(n.into()))
            }
            fn visit_f64<E>(self, n: f64) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(n.into()))
            }
            fn visit_str<E>(self, s: &str) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(s.into()))
            }
            fn visit_string<E>(self, s: String) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(s.into()))
            }
            fn visit_unit<E>(self) -> std::result::Result<Node, E> {
                Ok(Node::Leaf(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Node, A::Error> {
                let mut items = Vec::new();
                while let Some(n) = a.next_element()? {
                    items.push(n);
                }
                Ok(Node::Arr(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Node, A::Error> {
                let mut entries = Vec::new();
                while let Some(kv) = a.next_entry()? {
                    entries.push(kv);
                }
                Ok(Node::Obj(entries))
            }
        }
        d.deserialize_any(V)
    }
}

impl Serialize for Node {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Node::Obj(entries) => {
                let mut m = s.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    m.serialize_entry(k, v)?;
                }
                m.end()
            }
            Node::Arr(items) => s.collect_seq(items),
            Node::Leaf(v) => v.serialize(s),
        }
    }
}

impl Node {
    fn get(&self, key: &str) -> Option<&Value> {
        let Node::Obj(entries) = self else {
            return None;
        };
        entries.iter().find_map(|(k, v)| match v {
            Node::Leaf(v) if k == key => Some(v),
            _ => None,
        })
    }

    fn is(&self, key: &str, value: &str) -> bool {
        self.get(key).and_then(Value::as_str) == Some(value)
    }

    /// Replaces every image's or document's data (`{"type":"base64","data":…}`) with its
    /// size; true when one was.
    fn drop_images(&mut self) -> bool {
        let base64 = self.is("type", "base64");
        match self {
            Node::Obj(entries) => entries.iter_mut().fold(false, |any, (k, v)| {
                let size = match v {
                    Node::Leaf(Value::String(s)) if base64 && k == "data" && !dropped(s) => {
                        Some(s.len())
                    }
                    _ => None,
                };
                match size {
                    Some(n) => *v = Node::Leaf(format!("<{n} bytes dropped>").into()),
                    None => return v.drop_images() | any,
                }
                true
            }),
            Node::Arr(items) => items.iter_mut().fold(false, |any, v| v.drop_images() | any),
            Node::Leaf(_) => false,
        }
    }

    /// `drop_images` on a user's own message (`"type":"user"`, not claude's `isMeta`) but
    /// the images pasted in it (`message.content`'s own `"type":"image"` items).
    fn drop_unpasted(&mut self) -> bool {
        let own = self.is("type", "user") && self.get("isMeta") != Some(&Value::Bool(true));
        if !own {
            return self.drop_images();
        }
        let Node::Obj(entries) = self else {
            return false;
        };
        let mut changed = false;
        for (k, v) in entries.iter_mut() {
            changed |= match v {
                Node::Obj(message) if k == "message" => {
                    let mut changed = false;
                    for (k, v) in message.iter_mut() {
                        changed |= match v {
                            Node::Arr(items) if k == "content" => items
                                .iter_mut()
                                .filter(|i| !i.is("type", "image"))
                                .fold(false, |any, i| i.drop_images() | any),
                            _ => v.drop_images(),
                        };
                    }
                    changed
                }
                _ => v.drop_images(),
            };
        }
        changed
    }
}

/// An image's data as `drop_images` leaves it.
fn dropped(data: &str) -> bool {
    data.strip_prefix('<')
        .and_then(|d| d.strip_suffix(" bytes dropped>"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// claude's jsonl as stored: `api-request-blob` lines dropped, `toolUseResult` (a second
/// copy of each tool result) removed, every image's and document's data replaced by its
/// size but that of images pasted in a user's own message; the rest (every other line,
/// those that are not JSON) as it is, in order. Stripping again changes nothing.
pub fn strip_claude(content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len());
    let mut lines = content.split(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        // the last piece follows the last newline (empty when the file ends with one)
        let last = lines.peek().is_none();
        let Some(line) = strip_line(line) else {
            continue;
        };
        out.extend_from_slice(&line);
        if !last {
            out.push(b'\n');
        }
    }
    out
}

/// A line of claude's jsonl stripped, `None` to drop it.
fn strip_line(line: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
    let has = |s: &[u8]| line.windows(s.len()).any(|w| w == s);
    if !has(b"api-request-blob") && !has(b"toolUseResult") && !has(b"base64") {
        return Some(line.into());
    }
    let Ok(mut node) = serde_json::from_slice::<Node>(line) else {
        return Some(line.into());
    };
    if node.get("type").and_then(Value::as_str) == Some("api-request-blob") {
        return None;
    }
    let mut changed = false;
    if let Node::Obj(entries) = &mut node {
        let n = entries.len();
        entries.retain(|(k, _)| k != "toolUseResult");
        changed = entries.len() != n;
    }
    changed |= node.drop_unpasted();
    if !changed {
        return Some(line.into());
    }
    Some(serde_json::to_vec(&node).expect("JSON serializes").into())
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
/// unassigned under `machine` (the site's full name, `<node>/<site>`) and its project
/// (claude's project dir, or the dir's), anywhere with `all` (a box, whose every session is
/// the site's), else only under `base` (a host site: the rest of the host is not the
/// site's).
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

/// How a pass runs the script: argv, stdin, what reads its stdout (see `Driver::exec_site`).
type Runner<'a> = dyn Fn(&[String], Option<&[u8]>, &mut StdoutReader) -> Result<Option<(Output, Result<()>)>>
    + 'a;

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

/// Where a file of the checkout is written before it replaces `path` (its dir made).
fn tmp_for(path: &Path) -> Result<PathBuf> {
    let dir = path.parent().ok_or_else(|| fail!("bad transcript path"))?;
    fs::create_dir_all(dir)?;
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(dir.join(format!(".{file}.tmp")))
}

/// What `store_claude` stored.
struct Stored {
    /// The source's bytes stored: its whole lines.
    whole: u64,
    /// Their bytes as stored (stripped).
    written: u64,
    facts: Facts,
}

/// Stores a claude record's `n` bytes from `r` at `path`, stripped a line at a time: after
/// the stored file's first `after` bytes (the part they follow), else in its place. A last
/// line without its newline is still being written: left for the next export.
fn store_claude(path: &Path, after: Option<u64>, n: u64, r: &mut dyn BufRead) -> Result<Stored> {
    let tmp = tmp_for(path)?;
    let res = match after {
        Some(len) => fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(Into::into)
            .and_then(|mut f| {
                f.set_len(len)?;
                f.seek(SeekFrom::End(0))?;
                strip_into(f, n, r)
            }),
        None => fs::File::create(&tmp)
            .map_err(Into::into)
            .and_then(|f| strip_into(f, n, r))
            .and_then(|s| Ok(fs::rename(&tmp, path).map(|()| s)?)),
    };
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

fn strip_into(file: fs::File, n: u64, r: &mut dyn BufRead) -> Result<Stored> {
    let mut out = BufWriter::new(file);
    let mut s = Stored {
        whole: 0,
        written: 0,
        facts: Facts::default(),
    };
    let mut blob = Read::take(&mut *r, n);
    let mut line = Vec::new();
    loop {
        line.clear();
        if blob.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let Some(text) = line.strip_suffix(b"\n") else {
            continue;
        };
        s.whole += line.len() as u64;
        if let Some(text) = strip_line(text) {
            s.facts.add(&text);
            out.write_all(&text)?;
            out.write_all(b"\n")?;
            s.written += text.len() as u64 + 1;
        }
    }
    if blob.limit() > 0 {
        return Err(fail!("an export record is cut short"));
    }
    blob_end(r)?;
    out.flush()?;
    Ok(s)
}

/// Writes a blob's `n` bytes from `r` to `path` as they come.
fn copy_blob(path: &Path, n: u64, r: &mut dyn BufRead) -> Result<()> {
    let mut out = BufWriter::new(fs::File::create(path)?);
    if std::io::copy(&mut Read::take(&mut *r, n), &mut out)? != n {
        return Err(fail!("an export record is cut short"));
    }
    blob_end(r)?;
    out.flush()?;
    Ok(())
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
        let tmp = tmp_for(&path)?;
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
        let env = crate::git::identity(&self.dir);
        git_with(
            &self.dir,
            ["commit", "--quiet", "-m", &format!("sessions {today}")],
            &env,
            None,
        )?;
        Ok(true)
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
            let env = crate::git::identity(&self.dir);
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
/// site's full name). The script runs on the site (`no_start`: not if it is stopped); `lock`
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
    let run = |argv: &[String], stdin: Option<&[u8]>, read: &mut StdoutReader| {
        driver.exec_site(argv, stdin, no_start, Some(IDLE), read)
    };
    let filing = |base: &str, dir: &str, project: Option<&str>| {
        site_filing(base, dir, all, machine, project)
    };
    pass(tr, lock, &run, &["list", scope], &filing)
}

/// The host pass: every claude session of the host's claude config `dirs` (each `projects`
/// dir read once, however many configs share it through a link), read here, never
/// written. One that ran in a host site's dir (`sites`: full name, dir) is filed as that
/// site's pass files it (under its stew: never twice); the rest under `unassigned/<machine>/`
/// (the node).
pub fn export_host(
    tr: &Transcripts,
    lock: &std::sync::Mutex<()>,
    dirs: &[PathBuf],
    machine: &str,
    sites: &[(String, String)],
) -> Result<Report> {
    let run = |argv: &[String], stdin: Option<&[u8]>, read: &mut StdoutReader| {
        let launch = crate::driver::Launch {
            argv: argv.to_vec(),
            cwd: Some(PathBuf::from("/")),
            env: vec![],
        };
        crate::driver::run_stream(&launch, stdin, Some(IDLE), read).map(Some)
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
    let mut listed = Vec::new();
    let Some((out, read)) = run(&sh(EXPORT, list_args), None, &mut |r| {
        listed = read_all(r)?;
        Ok(())
    })?
    else {
        return Ok(Exported::NotRunning);
    };
    ran("listing its sessions", &out, read)?;
    let mut report = Report::default();
    let mut base = None;
    let mut oc_version = None;
    let mut claude: Vec<ClaudeSession> = Vec::new();
    let mut lists: Vec<(String, Vec<u8>)> = Vec::new();
    for (f, blob) in listed {
        match blob {
            None => match f[0].as_str() {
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
                            size: None,
                            stored_size: None,
                        },
                    });
                }
                "E" if f.len() >= 3 => report.problems.push(Problem {
                    stew: concerns(base.as_deref().unwrap_or("/"), &f[1]),
                    text: f[2..].join(" "),
                }),
                _ => return Err(fail!("bad export line: {}", f.join("\t"))),
            },
            Some(bytes) if f[0] == "O" && f.len() == 2 => lists.push((f[1].clone(), bytes)),
            Some(_) => return Err(fail!("bad export record: {}", f.join("\t"))),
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
                    size: None,
                    stored_size: None,
                },
            });
        }
    }
    report.sessions = claude.len() + oc.len();

    // what changed since the last export
    let mut wanted = String::new();
    let mut by_file: BTreeMap<String, (String, String, Meta, Option<Meta>)> = BTreeMap::new();
    for c in claude {
        let had = tr.meta(&c.folder, &c.key);
        let content = tr.path(&c.folder, &format!("{}.jsonl", c.key));
        if had.as_ref().and_then(|m| m.sha256.as_ref()) == c.meta.sha256.as_ref()
            && content.is_file()
        {
            continue;
        }
        // from where the stored part ends, if the stored file has it
        let from = had
            .as_ref()
            .filter(|m| {
                m.stored_size.is_some_and(|n| {
                    fs::metadata(&content).is_ok_and(|f| f.is_file() && f.len() >= n)
                })
            })
            .and_then(|m| m.size)
            .unwrap_or(0);
        wanted.push_str(&format!("C\t{}\t{from}\n", c.file));
        by_file.insert(c.file, (c.folder, c.key, c.meta, had));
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
            .map(|(_, _, m, _)| m.stew.clone())
            .or_else(|| by_id.get(key).map(|(_, m)| m.stew.clone()))
    };
    // what was sent, or said not to be
    let mut answered = BTreeSet::new();
    let mut read = |r: &mut dyn BufRead| -> Result<()> {
        while let Some(rec) = next_rec(r)? {
            // a record at a time, written as it is read
            let _lock = lock.lock().unwrap_or_else(|p| p.into_inner());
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
                Rec::Blob(f, n) if f.len() == 4 && f[0] == "F" && f[1] == "C" => {
                    let Some((folder, key, mut meta, had)) = by_file.get(&f[2]).cloned() else {
                        return Err(fail!("the export sent {}, which was not asked for", f[2]));
                    };
                    let from: u64 = f[3]
                        .parse()
                        .map_err(|_| fail!("bad export record: {}", f.join("\t")))?;
                    // what follows the stored part, or all of it
                    let after = match had.filter(|_| from > 0) {
                        Some(had) if had.size == Some(from) && had.stored_size.is_some() => {
                            Some(had)
                        }
                        _ if from > 0 => {
                            return Err(fail!("the export sent {} from {from}, not asked", f[2]));
                        }
                        _ => None,
                    };
                    let path = tr.path(&folder, &format!("{key}.jsonl"));
                    let stored = after.as_ref().and_then(|h| h.stored_size);
                    let s = store_claude(&path, stored, n, r)?;
                    match after {
                        Some(had) => {
                            meta.version = s.facts.version.or(had.version);
                            meta.created = had.created.or(s.facts.created);
                            meta.updated = s.facts.updated.or(had.updated);
                        }
                        None => {
                            meta.version = s.facts.version;
                            meta.created = s.facts.created;
                            meta.updated = s.facts.updated;
                        }
                    }
                    meta.size = Some(from + s.whole);
                    meta.stored_size = Some(stored.unwrap_or(0) + s.written);
                    // a line still being written: sent the next time, changed or not
                    if s.whole < n {
                        meta.sha256 = None;
                    }
                    report.written += usize::from(stored.is_none() || s.written > 0);
                    report.written += usize::from(tr.put_meta(&folder, &key, &meta)?);
                    answered.insert(f[2].clone());
                }
                // a sub-agent's own meta from claude, beside our metadata
                Rec::Blob(f, n) if f.len() == 3 && f[0] == "F" && f[1] == "M" => {
                    let Some((folder, key, _, _)) = by_file.get(&f[2]) else {
                        return Err(fail!("the export sent {}, which was not asked for", f[2]));
                    };
                    let bytes = read_blob(r, n)?;
                    report.written +=
                        usize::from(tr.put(folder, &format!("{key}.claude-meta.json"), &bytes)?);
                }
                Rec::Blob(f, n) if f.len() == 3 && f[0] == "F" && f[1] == "O" => {
                    let Some((folder, meta)) = by_id.get(&f[2]) else {
                        return Err(fail!(
                            "the export sent opencode session {}, which was not asked for",
                            f[2]
                        ));
                    };
                    answered.insert(f[2].clone());
                    let key = format!("opencode-{}", meta.session);
                    let path = tr.path(folder, &format!("{key}.json"));
                    let tmp = tmp_for(&path)?;
                    if let Err(e) = copy_blob(&tmp, n, r) {
                        let _ = fs::remove_file(&tmp);
                        return Err(e);
                    }
                    // JSON, checked as it is read: nothing of it kept
                    let json = fs::File::open(&tmp).is_ok_and(|f| {
                        serde_json::from_reader::<_, serde::de::IgnoredAny>(BufReader::new(f))
                            .is_ok()
                    });
                    if !json {
                        let _ = fs::remove_file(&tmp);
                        report.problems.push(Problem {
                            stew: Some(meta.stew.clone()),
                            text: format!("opencode session export {}: not JSON", f[2]),
                        });
                        continue;
                    }
                    fs::rename(&tmp, &path)?;
                    report.written += 1;
                    report.written += usize::from(tr.put_meta(folder, &key, meta)?);
                }
                _ => return Err(fail!("bad export record from send")),
            }
        }
        Ok(())
    };
    let (out, read) = run(&sh(EXPORT, &["send"]), Some(wanted.as_bytes()), &mut read)?
        .ok_or_else(|| fail!("sending its sessions failed: the site stopped meanwhile"))?;
    ran("sending its sessions", &out, read)?;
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

    fn records(out: &[u8]) -> Result<Vec<Held>> {
        read_all(&mut &out[..])
    }

    #[test]
    fn parses_records() {
        let v = |f: &[&str]| f.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let out = b"R\t/w\nO\t.\t3\n[1]\nC\t/h/a.jsonl\tab\t/w\nF\tC\t/h/a.jsonl\t0\t2\n{}\nN\tses_1\tgone\nDONE\n";
        let r = records(out).unwrap();
        assert_eq!(r.len(), 5);
        assert_eq!(r[4], (v(&["N", "ses_1", "gone"]), None));
        assert_eq!(r[1], (v(&["O", "."]), Some(b"[1]".to_vec())));
        assert_eq!(
            r[3],
            (v(&["F", "C", "/h/a.jsonl", "0"]), Some(b"{}".to_vec()))
        );
        // a blob may hold newlines and DONE lines
        let r = records(b"O\t.\t6\nDONE\n\n\nDONE\n").unwrap();
        assert_eq!(r[0], (v(&["O", "."]), Some(b"DONE\n\n".to_vec())));
        for bad in [
            &b""[..],
            b"R\t/w\n",
            b"DONE\nx\n",
            b"O\t.\t9\n[1]\nDONE\n",
            b"O\t.\t1\n[1]\nDONE\n",
            b"O\t.\tx\n[\nDONE\n",
            b"O\t.\t3\n[1]",
            b"what\nDONE\n",
        ] {
            assert!(records(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn stores_claude_a_line_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a/claude-s.jsonl");
        let store = |after, blob: &[u8]| {
            let mut out = blob.to_vec();
            out.extend_from_slice(b"\nDONE\n");
            let mut r = &out[..];
            let s = store_claude(&path, after, blob.len() as u64, &mut r);
            s.map(|s| (s.whole, s.written, s.facts, r.len()))
        };
        let line = |t: &str| format!("{{\"timestamp\":\"{t}\",\"toolUseResult\":1}}\n");
        let stripped = |t: &str| format!("{{\"timestamp\":\"{t}\"}}\n");
        // in its place; a last line without its newline waits
        let first = format!("{}{}{{\"part", line("t1"), line("t2"));
        let (whole, written, facts, left) = store(None, first.as_bytes()).unwrap();
        assert_eq!((whole, left), ((line("t1").len() * 2) as u64, 5));
        let both = stripped("t1") + &stripped("t2");
        assert_eq!(written, both.len() as u64);
        assert_eq!(fs::read_to_string(&path).unwrap(), both);
        assert_eq!(
            (facts.created.as_deref(), facts.updated.as_deref()),
            (Some("t1"), Some("t2"))
        );
        // after the stored part, what a write cut short left beyond it dropped
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"half").unwrap();
        let (_, written, facts, _) = store(Some(both.len() as u64), line("t3").as_bytes()).unwrap();
        assert_eq!(written, stripped("t3").len() as u64);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            both.clone() + &stripped("t3")
        );
        assert_eq!(facts.created.as_deref(), Some("t3"));
        // cut short: an error, the stored file as it was
        let before = fs::read(&path).unwrap();
        let t4 = line("t4");
        let mut r = &t4.as_bytes()[..5];
        assert!(store_claude(&path, None, 40, &mut r).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!tmp.path().join("a/.claude-s.jsonl.tmp").exists());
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
        let mut facts = Facts::default();
        for line in [
            &b"{\"type\":\"summary\"}"[..],
            b"not json",
            b"{\"version\":\"1\",\"timestamp\":\"t1\"}",
            b"{\"version\":\"2\",\"timestamp\":\"t2\"}",
        ] {
            facts.add(line);
        }
        assert_eq!(
            (
                facts.version.as_deref(),
                facts.created.as_deref(),
                facts.updated.as_deref()
            ),
            (Some("2"), Some("t1"), Some("t2"))
        );
    }

    #[test]
    fn strips_claude() {
        let s = |text: &str| String::from_utf8(strip_claude(text.as_bytes())).unwrap();
        // api-request-blob lines go
        assert_eq!(
            s("{\"a\":1}\n{\"type\":\"api-request-blob\",\"blob\":\"x\"}\n{\"b\":2}\n"),
            "{\"a\":1}\n{\"b\":2}\n"
        );
        // toolUseResult goes, the rest in order
        assert_eq!(
            s(r#"{"z":1,"toolUseResult":{"stdout":"x"},"a":"toolUseResult"}"#),
            r#"{"z":1,"a":"toolUseResult"}"#
        );
        // images keep all but their data, anywhere in a line
        let img = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0K"}}]}]}}"#;
        let out = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"<8 bytes dropped>"}}]}]}}"#;
        assert_eq!(s(img), out);
        // all at once, and again: nothing changes
        let both = format!(
            "{}\n",
            img.replace(
                "{\"type\":\"user\",",
                "{\"type\":\"user\",\"toolUseResult\":[1],"
            )
        );
        assert_eq!(s(&both), format!("{out}\n"));
        assert_eq!(s(&s(&both)), format!("{out}\n"));
        // not JSON, JSON with none of it (byte for byte, even if it names them), the end
        // without a newline, empty lines: as they are
        for same in [
            "not json base64 toolUseResult\n",
            "{\"b\" : 1,  \"a\":\"\\u00e9 base64\"}\n",
            "{\"type\":\"base64\"}\n[{\"type\":\"base64\",\"data\":1}]\n",
            "{\"x\":1}\n\n{\"y\":2}",
            "",
            "\n",
        ] {
            assert_eq!(s(same), same);
        }
        // a dropped last line without a newline
        assert_eq!(
            s("{\"a\":1}\n{\"type\":\"api-request-blob\"}"),
            "{\"a\":1}\n"
        );
        // what Facts reads survives
        let line = r#"{"type":"assistant","version":"2.0.1","timestamp":"t","toolUseResult":{}}"#;
        let mut facts = Facts::default();
        facts.add(&strip_claude(line.as_bytes()));
        assert_eq!(
            (facts.version.as_deref(), facts.created.as_deref()),
            (Some("2.0.1"), Some("t"))
        );
    }

    #[test]
    fn keeps_images_pasted_by_the_user() {
        let s = |text: &str| String::from_utf8(strip_claude(text.as_bytes())).unwrap();
        let img = r#"{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0K"}}"#;
        let gone = img.replace("iVBORw0K", "<8 bytes dropped>");
        let pdf = r#"{"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0x"}}"#;
        let pdf_gone = pdf.replace("JVBERi0x", "<8 bytes dropped>");
        let user = |content: &str| {
            format!(r#"{{"type":"user","message":{{"role":"user","content":[{content}]}}}}"#)
        };
        // pasted in a user's message: kept; a pasted PDF, or one in a tool result: not
        let pasted = user(&format!(r#"{{"type":"text","text":"look"}},{img}"#));
        assert_eq!(s(&pasted), pasted);
        assert_eq!(s(&user(pdf)), user(&pdf_gone));
        let result = |i: &str| format!(r#"{{"type":"tool_result","content":[{i}]}}"#);
        assert_eq!(
            s(&user(&format!("{img},{}", result(img)))),
            user(&format!("{img},{}", result(&gone)))
        );
        // claude's own (isMeta), an assistant's, progress lines: dropped
        let meta = format!(
            r#"{{"type":"user","isMeta":true,"message":{{"role":"user","content":[{img}]}}}}"#
        );
        assert_eq!(s(&meta), meta.replace("iVBORw0K", "<8 bytes dropped>"));
        for t in ["assistant", "progress"] {
            let line = format!(r#"{{"type":"{t}","message":{{"content":[{img}]}}}}"#);
            assert_eq!(s(&line), line.replace("iVBORw0K", "<8 bytes dropped>"));
        }
        // base64 whose data is no string: what it holds is still looked at
        assert_eq!(
            s(r#"{"type":"base64","data":123,"nested":{"type":"base64","data":"abc"}}"#),
            r#"{"type":"base64","data":123,"nested":{"type":"base64","data":"<3 bytes dropped>"}}"#
        );
        // and again: nothing changes
        let all = format!("{pasted}\n{meta}\n{}\n", user(pdf));
        assert_eq!(s(&s(&all)), s(&all));
    }
}
