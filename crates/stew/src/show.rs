//! How the CLI prints status: the board as compact text, in the hub's grouping and order,
//! and one stew in full. What stews write goes through `printable`.

use crate::proto::{Group, LockEntry, RepoState, Stew};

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

/// A clone as it is now: `now: main, changed, 2 not pushed`, `now: detached 5f3c, clean`.
fn now(c: &RepoState) -> String {
    let mut words = vec![match (c.detached, c.branch.as_str()) {
        (true, b) => format!("detached {b}"),
        (false, "") => "no commit".into(),
        (false, b) => b.into(),
    }];
    if c.dirty {
        words.push("changed".into());
    }
    if c.ahead > 0 {
        words.push(format!("{} not pushed", c.ahead));
    }
    if !c.dirty && c.ahead == 0 {
        words.push("clean".into());
    }
    format!("now: {}", words.join(", "))
}

/// Its markers: what is being done to it, where it is placed (and why it can't be reached,
/// while it can't), blocked by what, its agents.
fn markers(s: &Stew) -> String {
    let mut m = String::new();
    if let Some(doing) = &s.busy {
        m.push_str(&format!("  [{doing}…]"));
    }
    if let Some(e) = &s.error {
        m.push_str(&format!("  [{}]", one_line(e)));
    }
    if let Some(site) = &s.site {
        let mut words = vec![site.clone()];
        if let Some(p) = &s.problem {
            words.push(format!("{p}: stew up {}", s.id));
        }
        if s.state == "done" {
            words.push(format!("done: stew down {}", s.id));
        }
        m.push_str(&format!("  [{}]", words.join(", ")));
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
pub fn board(groups: &[Group]) -> String {
    let mut out = String::new();
    for g in groups {
        out.push_str(&format!("{}\n", g.state));
        for s in &g.stews {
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

/// One stew in full: a line per field it has, its repos (up: as they are now too), agents
/// and URLs, and its log.
pub fn full(s: &Stew) -> String {
    let mut out = format!(
        "{}  {}\n",
        s.id,
        s.title.as_deref().map(one_line).unwrap_or_default()
    );
    let mut field = |name: &str, value: &str| out.push_str(&format!("{name:<8} {value}\n"));
    field("state", &s.state);
    if let Some(e) = &s.error {
        field("error", &one_line(e));
    }
    match (&s.site, &s.problem) {
        (Some(site), Some(p)) => field("placed", &format!("{site} ({p}: stew up {})", s.id)),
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
        let mut line = words.join("  ");
        if let Some(c) = s.clones.iter().find(|c| c.name == e.name) {
            line.push_str(&format!("  {}", now(c)));
        }
        field("repo", &line);
    }
    // up: what the lock does not name yet, and notes/
    for c in &s.clones {
        if !s.repos.iter().any(|e| e.name == c.name) {
            field("repo", &format!("{}  {}", c.name, now(c)));
        }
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
            site: Some("desktop/bento".into()),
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
            site: Some("desktop/bento".into()),
            live: Some("down".into()),
            problem: Some("box stopped".into()),
            busy: Some("taking down".into()),
            ..Stew::default()
        };
        let odd = Stew {
            id: "odd-elk".into(),
            state: "parked".into(),
            ..Stew::default()
        };
        let groups = crate::status::board(vec![c.clone(), b, a.clone(), odd]);
        assert_eq!(
            board(&groups),
            "active\n  brisk-otter  Port forwarding  [desktop/bento]  [blocked: calm-fox]  [claude-1 working]\n    Forward websockets.\n    repos: app@feat, lib@abcdef01\n    - 2026-11-28 ws works\nbacklog\n  calm-fox\ndone\n  old-yak  Old  [taking down…]  [desktop/bento, box stopped: stew up old-yak, done: stew down old-yak]\nparked\n  odd-elk\n"
        );
        let full = full(&Stew {
            log: Some("- a\n- b\n".into()),
            clones: vec![
                RepoState {
                    name: "app".into(),
                    branch: "feat".into(),
                    dirty: true,
                    ahead: 2,
                    ..RepoState::default()
                },
                RepoState {
                    name: "notes".into(),
                    branch: "stew/brisk-otter".into(),
                    ..RepoState::default()
                },
            ],
            ..a
        });
        assert!(
            full.contains("repo     app  https://h/x/app  feat  c0ffee00c0ffee  now: feat, changed, 2 not pushed\nrepo     lib  -  (detached)  abcdef0123\nrepo     notes  now: stew/brisk-otter, clean\n"),
            "{full}"
        );
        assert!(full.starts_with("brisk-otter  Port forwarding\nstate    active\nplaced   desktop/bento\nblocked  calm-fox\nneeds    calm-fox\nsummary  Forward\n         websockets.\n"), "{full}");
        assert!(
            full.contains("repo     lib  -  (detached)  abcdef0123\n"),
            "{full}"
        );
        assert!(full.ends_with("log\n  - a\n  - b\n"), "{full}");
    }
}
