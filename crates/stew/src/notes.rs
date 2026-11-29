//! A stew's files on its notes branch, as the tool knows them:
//! - `stew.yaml`: written at creation (`state`, `title` and `from` when there are ones),
//!   then people's and agents'; read leniently (unknown keys ignored). The tool writes it
//!   again only to set its `state:` line (`with_state`: `stew set`, `down --done`). `state:`
//!   is required.
//! - `LOG.md`: agents' dated lines; the first one is the tool's, at creation.
//! - `stew.lock`: the tool's only (`scripts/lock.sh`, the notes clone's pre-commit hook): each
//!   clone's name, remote, branch and commit.

use serde_yaml::Value;

use crate::error::{Result, fail};
use crate::proto::LockEntry;

/// What the tool reads of `stew.yaml`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meta {
    /// `backlog`, `active` or `done` (or whatever a person wrote).
    pub state: String,
    pub title: Option<String>,
    pub summary: Option<String>,
    /// The stews this one waits for.
    pub needs: Vec<String>,
    /// The stew it was made from.
    pub from: Option<String>,
}

/// `stew.yaml` as people and agents keep it: a YAML mapping with a `state:`. Scalars of any
/// kind read as text; a `needs` may be one id or a list.
pub fn parse_meta(text: &str) -> Result<Meta> {
    let v: Value = serde_yaml::from_str(text).map_err(|e| fail!("stew.yaml: {e}"))?;
    let Value::Mapping(m) = v else {
        return Err(fail!("stew.yaml is not a mapping"));
    };
    let text = |key: &str| m.get(key).and_then(scalar);
    let state = text("state").ok_or_else(|| fail!("stew.yaml has no `state:`"))?;
    let needs = match m.get("needs") {
        Some(Value::Sequence(s)) => s.iter().filter_map(scalar).collect(),
        Some(v) => scalar(v).into_iter().collect(),
        None => vec![],
    };
    Ok(Meta {
        state,
        title: text("title"),
        summary: text("summary"),
        needs,
        from: text("from"),
    })
}

fn scalar(v: &Value) -> Option<String> {
    let s = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    (!s.is_empty()).then_some(s)
}

/// A YAML scalar in single quotes (any text without a line break reads back as itself).
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The states `stew set` takes (`deleted`: hidden from the board).
pub const STATES: [&str; 4] = ["backlog", "active", "done", "deleted"];

/// `stew.yaml` with its `state:` line saying `state`, every other byte as it was (a comment
/// after a plain value stays). An error when the state is not a value on that line of its own
/// (a block or flow value, a mapping that is not a block): that one is set by hand.
pub fn with_state(text: &str, state: &str) -> Result<String> {
    let before = parse_meta(text)?;
    let mut out = String::with_capacity(text.len() + state.len());
    let mut found = false;
    for line in text.split_inclusive('\n') {
        let Some(rest) = line.strip_prefix("state:").filter(|_| !found) else {
            out.push_str(line);
            continue;
        };
        found = true;
        let body = rest.trim_end_matches(['\n', '\r']);
        let end = &rest[body.len()..];
        // `# …` after whitespace is a comment, unless the value is quoted
        let quoted = body.trim_start().starts_with(['\'', '"']);
        let hash = body
            .char_indices()
            .find(|&(i, c)| c == '#' && i > 0 && body[..i].ends_with([' ', '\t']))
            .map(|(i, _)| i);
        let comment = match hash {
            Some(i) if !quoted => &body[body[..i].trim_end().len()..],
            _ => "",
        };
        out.push_str(&format!("state: {state}{comment}{end}"));
    }
    let want = Meta {
        state: state.to_string(),
        ..before
    };
    if !found || parse_meta(&out).ok() != Some(want) {
        return Err(fail!(
            "stew.yaml's `state:` is not a value on a line of its own: set it there by hand"
        ));
    }
    Ok(out)
}

/// `stew.yaml` as the tool writes it at creation: `state`, then `title` and `from` when given.
pub fn initial_meta(state: &str, title: Option<&str>, from: Option<&str>) -> String {
    let mut out = format!("state: {state}\n");
    if let Some(t) = title {
        let one_line = t.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push_str(&format!("title: {}\n", quote(&one_line)));
    }
    if let Some(f) = from {
        out.push_str(&format!("from: {f}\n"));
    }
    out
}

/// `LOG.md`'s first line: `- <date> created[ from <id>]`.
pub fn initial_log(date: &str, from: Option<&str>) -> String {
    match from {
        Some(f) => format!("- {date} created from {f}\n"),
        None => format!("- {date} created\n"),
    }
}

/// The last line of `LOG.md` that says something.
pub fn last_line(log: &str) -> Option<String> {
    log.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(String::from)
}

/// `stew.lock` as the hook writes it: a YAML list, every value in single quotes.
pub fn lock_yaml(entries: &[LockEntry]) -> String {
    if entries.is_empty() {
        return "[]\n".into();
    }
    let mut out = String::new();
    for e in entries {
        out.push_str(&format!("- name: {}\n", quote(&e.name)));
        for (key, value) in [
            ("remote", &e.remote),
            ("branch", &e.branch),
            ("commit", &e.commit),
        ] {
            if let Some(v) = value {
                out.push_str(&format!("  {key}: {}\n", quote(v)));
            }
        }
    }
    out
}

pub fn parse_lock(text: &str) -> Result<Vec<LockEntry>> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    serde_yaml::from_str(text).map_err(|e| fail!("stew.lock: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_is_read_leniently() {
        let m = parse_meta(
            "# mine\nstate: active\ntitle: 'Port: forwarding'\nsummary: |\n  Two\n  lines.\nneeds: [a-b, c-d]\nfrom: e-f\nmine: {x: 1}\n",
        )
        .unwrap();
        assert_eq!(m.state, "active");
        assert_eq!(m.title.as_deref(), Some("Port: forwarding"));
        assert_eq!(m.summary.as_deref(), Some("Two\nlines."));
        assert_eq!(m.needs, ["a-b", "c-d"]);
        assert_eq!(m.from.as_deref(), Some("e-f"));
        let m = parse_meta("state: done\nneeds: a-b\ntitle: 42\n").unwrap();
        assert_eq!(
            (m.needs, m.title.as_deref()),
            (vec!["a-b".to_string()], Some("42"))
        );
        assert!(parse_meta("title: No state\n").is_err());
        assert!(parse_meta("").is_err());
        assert!(parse_meta("state: [").is_err());
        assert!(parse_meta("- a\n").is_err());
    }

    #[test]
    fn initial_files_read_back() {
        let y = initial_meta("active", Some("It's  a\ntitle: yes"), Some("calm-fox"));
        assert_eq!(
            y,
            "state: active\ntitle: 'It''s a title: yes'\nfrom: calm-fox\n"
        );
        let m = parse_meta(&y).unwrap();
        assert_eq!(m.title.as_deref(), Some("It's a title: yes"));
        assert_eq!(initial_meta("backlog", None, None), "state: backlog\n");
        assert_eq!(initial_log("2026-11-28", None), "- 2026-11-28 created\n");
        assert_eq!(
            last_line("- a\n- 2026-11-28 b\n\n"),
            Some("- 2026-11-28 b".into())
        );
    }

    #[test]
    fn the_state_line_is_set_alone() {
        let y =
            "# mine\nstate: active            # required\ntitle: 'a: b'\nsummary: |\n  state: x\n";
        assert_eq!(
            with_state(y, "done").unwrap(),
            "# mine\nstate: done            # required\ntitle: 'a: b'\nsummary: |\n  state: x\n"
        );
        assert_eq!(
            with_state("title: t\r\nstate: 'it''s #1'\r\n", "backlog").unwrap(),
            "title: t\r\nstate: backlog\r\n"
        );
        assert_eq!(with_state("state: done", "done").unwrap(), "state: done");
        for odd in [
            "state: |\n  active\n",
            "state:\n  active\n",
            "{state: active}\n",
            "title: t\n",
        ] {
            assert!(with_state(odd, "done").is_err(), "{odd}");
        }
    }

    #[test]
    fn locks_read_back() {
        let entries = vec![
            LockEntry {
                name: "app".into(),
                remote: Some("https://h/x/app".into()),
                branch: Some("it's/#1".into()),
                commit: Some("c0ffee".into()),
            },
            LockEntry {
                name: "detached".into(),
                remote: None,
                branch: None,
                commit: Some("abc".into()),
            },
        ];
        let text = lock_yaml(&entries);
        assert_eq!(parse_lock(&text).unwrap(), entries);
        assert_eq!(parse_lock(&lock_yaml(&[])).unwrap(), vec![]);
        assert_eq!(parse_lock("").unwrap(), vec![]);
    }
}
