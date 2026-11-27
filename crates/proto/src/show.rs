//! How both clients print stews, so `stew ls` on the host and `stew ls --from .` in a stew
//! read the same (and `stew status` and `stew inbox` in both).

use std::time::{SystemTime, UNIX_EPOCH};

use crate::{CreationInfo, Listed, Message};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `text` without control characters (C0, C1, DEL) except newlines: titles, READMEs and
/// agents' status are written in stews, and an escape sequence must not reach the terminal
/// of whoever lists them.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
}

/// `now`, `5m`, `3h`, `2d`.
pub fn age(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "now".into(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// The short form of an id: its 4 random chars.
pub fn short(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(_, s)| s)
}

/// One line per stew: title, short id, site, state, agents, age; with `long`, its README
/// indented under it. Then a line per creation in progress or failed.
pub fn table(stews: &[Listed], creations: &[CreationInfo], long: bool) -> String {
    let now = now();
    let rows: Vec<[String; 5]> = stews
        .iter()
        .map(|t| {
            let agents: Vec<String> = t
                .agents
                .iter()
                .map(|a| {
                    let name = a.address.rsplit_once('/').map_or(&*a.address, |(_, n)| n);
                    format!("{name} {}", a.status)
                })
                .collect();
            let age = if t.updated > 0 {
                age(now - t.updated)
            } else {
                "?".into()
            };
            [
                t.title.clone(),
                short(&t.id).to_string(),
                t.site.clone().unwrap_or_else(|| "-".into()),
                t.state.clone(),
                format!("{age:>4}  {}", agents.join(", ")),
            ]
        })
        .collect();
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (w0, w1, w2, w3) = (width(0), width(1), width(2), width(3));
    let mut out = String::new();
    for (t, r) in stews.iter().zip(&rows) {
        let line = format!(
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
            r[0], r[1], r[2], r[3], r[4]
        );
        out.push_str(line.trim_end());
        out.push('\n');
        if long {
            for l in t.readme.lines() {
                out.push_str(format!("    {l}").trim_end());
                out.push('\n');
            }
            if !t.readme.is_empty() {
                out.push('\n');
            }
        }
    }
    for c in creations {
        let what = match &c.error {
            Some(e) => format!("creation {}: {e}", c.state),
            None => format!("creation {}", c.state),
        };
        out.push_str(&format!("{}  {what}\n", c.id));
    }
    printable(&out)
}

/// `stew status`'s groups in order, with their headings.
const GROUPS: [(&str, &str); 4] = [
    ("done", "Done"),
    ("in_progress", "In progress"),
    ("ready", "Ready"),
    ("waiting", "Waiting"),
];

/// `stew status`: under each group's heading a line per stew: title, short id, where it is,
/// its agents (`no agents` on a site), and its status line (the last notes commit; a done
/// one's date and note; a waiting one's what it waits for first); under it, its URLs.
pub fn status(stews: &[Listed]) -> String {
    let rows: Vec<[String; 5]> = stews
        .iter()
        .map(|t| {
            let agents: Vec<String> = t
                .agents
                .iter()
                .map(|a| {
                    let name = a.address.rsplit_once('/').map_or(&*a.address, |(_, n)| n);
                    format!("{name} {}", a.status)
                })
                .collect();
            let agents = match (agents.is_empty(), &t.site) {
                (false, _) => agents.join(", "),
                (true, Some(_)) => "no agents".into(),
                (true, None) => String::new(),
            };
            let line = match &t.done {
                Some(d) => format!("{}: {}", d.date, d.note.lines().next().unwrap_or_default()),
                None if !t.waiting.is_empty() => {
                    let on: Vec<&str> = t.waiting.iter().map(|w| short(w)).collect();
                    format!("waits for {}; {}", on.join(", "), t.subject)
                }
                None => t.subject.clone(),
            };
            [
                t.title.clone(),
                short(&t.id).to_string(),
                match &t.site {
                    Some(site) => format!("{site} {}", t.state),
                    None => t.state.clone(),
                },
                agents,
                line,
            ]
        })
        .collect();
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (w0, w1, w2, w3) = (width(0), width(1), width(2), width(3));
    let mut out = String::new();
    for (group, heading) in GROUPS {
        let mut lines = stews
            .iter()
            .zip(&rows)
            .filter(|(t, _)| t.group.as_deref() == Some(group))
            .peekable();
        if lines.peek().is_none() {
            continue;
        }
        out.push_str(heading);
        out.push('\n');
        for (t, r) in lines {
            let line = format!(
                "  {:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
                r[0], r[1], r[2], r[3], r[4]
            );
            out.push_str(line.trim_end());
            out.push('\n');
            for p in &t.ports {
                out.push_str(&format!("    {}\n", p.url));
            }
        }
    }
    printable(&out)
}

/// `stew inbox`: a line per message: its reference, date, sender, first line of text.
pub fn inbox(messages: &[Message]) -> String {
    let mut out = String::new();
    for m in messages {
        let first = m.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let seen = m
            .seen
            .as_ref()
            .map(|s| format!(" (seen {s})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}  {}  {}{seen}  {first}\n",
            m.reference(),
            m.date,
            m.from
        ));
    }
    printable(&out)
}

/// One message in full: its reference, its front matter, a blank line, its text.
pub fn message(m: &Message) -> String {
    let mut out = format!("{}\nfrom: {}\ndate: {}\n", m.reference(), m.from, m.date);
    if let Some(r) = &m.re {
        out.push_str(&format!("re: {r}\n"));
    }
    if let Some(s) = &m.seen {
        out.push_str(&format!("seen: {s}\n"));
    }
    out.push('\n');
    out.push_str(&m.text);
    if !m.text.ends_with('\n') {
        out.push('\n');
    }
    printable(&out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn printable() {
        assert_eq!(
            super::printable("a\x1b]52;c;eA==\x07b\u{9b}2Jc\x7f\td\ne"),
            "a]52;c;eA==b2Jcd\ne"
        );
    }

    #[test]
    fn status_lists_urls() {
        let stew: crate::Listed = serde_json::from_str(
            r#"{"id": "a-k3fq", "title": "A", "site": "desktop", "state": "running",
                "updated": 0, "subject": "s", "group": "ready",
                "ports": [{"alias": "web", "port": 8080, "repo": "app",
                           "url": "http://web.k3fq.stew:7080/"}]}"#,
        )
        .unwrap();
        assert_eq!(
            super::status(&[stew]),
            "Ready\n  A  k3fq  desktop running  no agents  s\n    http://web.k3fq.stew:7080/\n"
        );
    }
}
