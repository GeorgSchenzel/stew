//! How the CLI prints status: the board as compact text, one stew in full. What stews
//! write goes through `printable`.

use crate::proto::{LockEntry, Stew};

/// The board's columns in order; any other state comes after them, by name.
const COLUMNS: [&str; 3] = ["active", "backlog", "done"];

/// `text` without control characters (C0, C1, DEL) except newlines: titles, logs and
/// agents' status are written in stews, and an escape sequence must not reach the terminal
/// of whoever lists them.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `a@main`, `a@<commit>` (detached), or `a`.
fn repo(e: &LockEntry) -> String {
    match (&e.branch, &e.commit) {
        (Some(b), _) => format!("{}@{b}", e.name),
        (None, Some(c)) => format!("{}@{}", e.name, &c[..c.len().min(8)]),
        (None, None) => e.name.clone(),
    }
}

/// Its markers: where it is placed, blocked by what, its agents.
fn markers(s: &Stew) -> String {
    let mut m = String::new();
    if let Some(site) = &s.site {
        let live = s.live.as_deref().unwrap_or("?");
        if s.state == "done" {
            m.push_str(&format!("  [{site} {live}, done: stew down {}]", s.id));
        } else {
            m.push_str(&format!("  [{site} {live}]"));
        }
    }
    if !s.blocked.is_empty() {
        m.push_str(&format!("  [blocked: {}]", s.blocked.join(", ")));
    }
    for a in &s.agents {
        let name = a.address.rsplit_once('/').map_or(&*a.address, |(_, n)| n);
        m.push_str(&format!("  [{name} {}]", a.status));
    }
    m
}

/// The board: under each state a stew per entry, its id, title and markers, then its
/// summary, its repos and its last log line, each on a line of its own when it has one.
pub fn board(stews: &[Stew]) -> String {
    let mut states: Vec<&str> = COLUMNS.to_vec();
    let mut others: Vec<&str> = stews
        .iter()
        .map(|s| s.state.as_str())
        .filter(|s| !COLUMNS.contains(s))
        .collect();
    others.sort();
    others.dedup();
    states.extend(others);
    let mut out = String::new();
    for state in states {
        let mut column = stews.iter().filter(|s| s.state == state).peekable();
        if column.peek().is_none() {
            continue;
        }
        out.push_str(&format!("{state}\n"));
        for s in column {
            let title = s.title.as_deref().map(one_line).unwrap_or_default();
            let line = format!("  {}  {title}{}", s.id, markers(s));
            out.push_str(line.trim_end());
            out.push('\n');
            if let Some(sum) = &s.summary {
                out.push_str(&format!("    {}\n", one_line(sum)));
            }
            if !s.repos.is_empty() {
                let repos: Vec<String> = s.repos.iter().map(repo).collect();
                out.push_str(&format!("    repos: {}\n", repos.join(", ")));
            }
            if let Some(l) = &s.last {
                out.push_str(&format!("    {}\n", one_line(l)));
            }
        }
    }
    printable(&out)
}

/// One stew in full: a line per field it has, its repos, agents and URLs, and its log.
pub fn full(s: &Stew) -> String {
    let mut out = format!(
        "{}  {}\n",
        s.id,
        s.title.as_deref().map(one_line).unwrap_or_default()
    );
    let mut field = |name: &str, value: &str| out.push_str(&format!("{name:<8} {value}\n"));
    field("state", &s.state);
    match (&s.site, &s.live) {
        (Some(site), Some(live)) => field("placed", &format!("{site} ({live})")),
        (Some(site), None) => field("placed", site),
        (None, _) => field("placed", "no"),
    }
    if !s.blocked.is_empty() {
        field("blocked", &s.blocked.join(", "));
    }
    if !s.needs.is_empty() {
        field("needs", &s.needs.join(", "));
    }
    if let Some(f) = &s.from {
        field("from", f);
    }
    if let Some(sum) = &s.summary {
        field("summary", &sum.trim().replace('\n', "\n         "));
    }
    for e in &s.repos {
        let words = [
            e.name.as_str(),
            e.remote.as_deref().unwrap_or("-"),
            e.branch.as_deref().unwrap_or("(detached)"),
            e.commit.as_deref().unwrap_or("-"),
        ];
        field("repo", &words.join("  "));
    }
    for a in &s.agents {
        field(
            "agent",
            &format!("{}  {}  {}", a.address, a.program, a.status),
        );
    }
    for p in &s.ports {
        field("url", &p.url);
    }
    if let Some(log) = &s.log {
        out.push_str("log\n");
        for l in log.lines() {
            out.push_str(&format!("  {l}\n"));
        }
    }
    printable(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::AgentInfo;

    #[test]
    fn printable_drops_escapes() {
        assert_eq!(
            printable("a\x1b]52;c;eA==\x07b\u{9b}2Jc\x7f\td\ne"),
            "a]52;c;eA==b2Jcd\ne"
        );
    }

    #[test]
    fn a_board_and_one_stew() {
        let a = Stew {
            id: "brisk-otter".into(),
            state: "active".into(),
            title: Some("Port forwarding".into()),
            summary: Some("Forward\nwebsockets.".into()),
            needs: vec!["calm-fox".into()],
            blocked: vec!["calm-fox".into()],
            site: Some("desktop".into()),
            live: Some("up".into()),
            repos: vec![
                LockEntry {
                    name: "app".into(),
                    remote: Some("https://h/x/app".into()),
                    branch: Some("feat".into()),
                    commit: Some("c0ffee00c0ffee".into()),
                },
                LockEntry {
                    name: "lib".into(),
                    commit: Some("abcdef0123".into()),
                    ..LockEntry::default()
                },
            ],
            last: Some("- 2026-11-28 ws works".into()),
            agents: vec![AgentInfo {
                address: "brisk-otter/claude-1".into(),
                program: "claude".into(),
                status: "working".into(),
            }],
            ..Stew::default()
        };
        let b = Stew {
            id: "calm-fox".into(),
            state: "backlog".into(),
            ..Stew::default()
        };
        let c = Stew {
            id: "old-yak".into(),
            state: "done".into(),
            title: Some("Old".into()),
            site: Some("desktop".into()),
            live: Some("not running".into()),
            ..Stew::default()
        };
        let odd = Stew {
            id: "odd-elk".into(),
            state: "parked".into(),
            ..Stew::default()
        };
        assert_eq!(
            board(&[c.clone(), b, a.clone(), odd]),
            "active\n  brisk-otter  Port forwarding  [desktop up]  [blocked: calm-fox]  [claude-1 working]\n    Forward websockets.\n    repos: app@feat, lib@abcdef01\n    - 2026-11-28 ws works\nbacklog\n  calm-fox\ndone\n  old-yak  Old  [desktop not running, done: stew down old-yak]\nparked\n  odd-elk\n"
        );
        let full = full(&Stew {
            log: Some("- a\n- b\n".into()),
            ..a
        });
        assert!(full.starts_with("brisk-otter  Port forwarding\nstate    active\nplaced   desktop (up)\nblocked  calm-fox\nneeds    calm-fox\nsummary  Forward\n         websockets.\n"), "{full}");
        assert!(
            full.contains("repo     lib  -  (detached)  abcdef0123\n"),
            "{full}"
        );
        assert!(full.ends_with("log\n  - a\n  - b\n"), "{full}");
    }
}
