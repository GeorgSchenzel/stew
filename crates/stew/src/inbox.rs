//! Stews' inboxes: one markdown file per message in `inbox/` on the receiving stew's notes
//! branch, never deleted, written through the hub's mirror: `send` adds a file, `seen`
//! sets `seen:` in one. A file is a YAML front matter (`from`, `date`, `re`, `seen`) and
//! the text; one committed by hand reads the same. Nothing is pushed at anyone: a stew reads
//! its inbox when it asks (`stew inbox`), e.g. once a rejected notes push made it pull.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_yaml::{Mapping, Value};
use stew_proto::{Message, Reply};

use crate::config::Config;
use crate::daemon::{Hub, progress};
use crate::error::{Result, fail};
use crate::id;

/// A message file's front matter.
#[derive(Default)]
struct Front {
    from: String,
    date: String,
    re: Option<String>,
    seen: Option<String>,
}

/// The front matter in `head`, its values read as text whatever YAML makes of them (`re:
/// 42`, `from: 1000`): `None` only when it is no YAML mapping.
fn front(head: &str) -> Option<Front> {
    let map: Mapping = serde_yaml::from_str(head).ok()?;
    let get = |key: &str| match map.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    Some(Front {
        from: get("from").unwrap_or_default(),
        date: get("date").unwrap_or_default(),
        re: get("re"),
        seen: get("seen"),
    })
}

/// `text` as a YAML scalar that reads back as that text (quoted when YAML would read
/// it as something else, a number say).
fn scalar(text: &str) -> String {
    serde_yaml::to_string(text)
        .map(|s| s.trim_end().to_string())
        .unwrap_or_else(|_| text.to_string())
}

/// A message file: the front matter `send` writes, then the text.
fn message_file(from: &str, date: &str, re: Option<&str>, text: &str) -> String {
    let mut content = format!("---\nfrom: {}\ndate: {date}\n", scalar(from));
    if let Some(r) = re {
        content.push_str(&format!("re: {}\n", scalar(r)));
    }
    content.push_str("---\n");
    content.push_str(text);
    if !text.ends_with('\n') {
        content.push('\n');
    }
    content
}

/// A message file's front matter and text, when it has a front matter.
fn split(content: &str) -> Option<(&str, &str)> {
    let rest = content.strip_prefix("---\n")?;
    rest.split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|head| (head, "")))
}

/// A message from its file (no readable front matter: all of it is the text).
pub fn parse(stew: &str, name: &str, content: &str) -> Message {
    let (front, text) = match split(content) {
        Some((head, body)) => match front(head) {
            Some(f) => (f, body),
            None => (Front::default(), content),
        },
        None => (Front::default(), content),
    };
    Message {
        stew: stew.to_string(),
        name: name.to_string(),
        from: front.from,
        date: front.date,
        re: front.re,
        seen: front.seen,
        text: text.to_string(),
    }
}

/// `content` with `seen: <date>` added to its front matter (one made when it has none);
/// `None` when it is seen already.
pub fn mark_seen(content: &str, date: &str) -> Option<String> {
    match split(content) {
        Some((head, body)) => {
            if front(head).is_some_and(|f| f.seen.is_some()) {
                return None;
            }
            Some(format!("---\n{head}\nseen: {date}\n---\n{body}"))
        }
        None => Some(format!("---\nseen: {date}\n---\n{content}")),
    }
}

/// The sender's name from the host CLI (its user): lowercase letters, digits and dashes.
pub fn sender(name: Option<&str>) -> Result<String> {
    let name = name.unwrap_or_default().trim().to_lowercase();
    let ok = !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        return Err(fail!(
            "'{name}' can't sign a message (lowercase letters, digits and dashes)"
        ));
    }
    Ok(name)
}

/// The file name (without `.md`) a message is named by in `id`'s inbox: its name, its
/// file name, or its reference (`<short id>/<name>`, of this stew).
fn message_name(id: &str, arg: &str) -> Result<String> {
    let (stew, name) = match arg.split_once('/') {
        Some((s, n)) => (Some(s), n),
        None => (None, arg),
    };
    if let Some(s) = stew
        && s != id
        && s != id::suffix(id)
    {
        return Err(fail!(
            "{arg} is a message in another stew's inbox, not {id}'s"
        ));
    }
    let name = name.strip_suffix(".md").unwrap_or(name);
    let ok = !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok {
        return Err(fail!("'{arg}' is not a message's name"));
    }
    Ok(name.to_string())
}

impl Hub {
    /// Adds a message from `from` (a stew's id, or the host's sender) to `to`'s inbox, as
    /// `inbox/<YYYY-MM-DD-HHMM>-<sender>.md` (a stew sender by its short id).
    pub fn send(&self, to: &str, from: &str, text: &str, re: Option<&str>) -> Result<Reply> {
        id::check(to)?;
        if text.trim().is_empty() {
            return Err(fail!("an empty message"));
        }
        if text.len() > stew_proto::MAX_BRIEF {
            return Err(fail!(
                "the message is longer than {} bytes",
                stew_proto::MAX_BRIEF
            ));
        }
        let re = re.map(str::trim).filter(|r| !r.is_empty());
        if let Some(r) = re
            && !r
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
        {
            return Err(fail!(
                "'{r}' is not a message's reference (<short id>/<name>)"
            ));
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let date = id::minute(secs);
        let (day, time) = date.split_once(' ').unwrap_or((&date, ""));
        let signed = if id::check(from).is_ok() {
            id::suffix(from)
        } else {
            from
        };
        let stem = format!("{day}-{}-{signed}", time.replace(':', ""));
        let content = message_file(from, &date, re, text);
        let config = Config::load(&self.paths)?;
        progress(&format!("{to}: adding the message to its inbox"));
        let name = {
            let mirror = self.mirror(&config)?;
            let _lock = self.mirror_lock();
            mirror.ensure()?;
            mirror.add_message(to, &stem, &content)?
        };
        Ok(Reply::Inbox {
            messages: vec![parse(to, &name, &content)],
            warnings: vec![],
        })
    }

    /// `id`'s messages not seen yet (`all`: every one), oldest first, after a fetch (a
    /// failed one is a warning).
    pub fn inbox(&self, id: &str, all: bool) -> Result<Reply> {
        id::check(id)?;
        let config = Config::load(&self.paths)?;
        let mut warnings = Vec::new();
        let files = {
            let mirror = self.mirror(&config)?;
            let _lock = self.mirror_lock();
            mirror.ensure()?;
            if let Err(e) = mirror.fetch() {
                warnings.push(format!("{e} (using the last fetched state)"));
            }
            mirror.inbox(id)?
        };
        let messages = files
            .iter()
            .map(|(name, content)| parse(id, name, content))
            .filter(|m| all || m.seen.is_none())
            .collect();
        Ok(Reply::Inbox { messages, warnings })
    }

    /// One message of `id`'s inbox, marked seen today unless it is (a commit on its branch).
    pub fn seen(&self, id: &str, arg: &str) -> Result<Reply> {
        id::check(id)?;
        let name = message_name(id, arg)?;
        let config = Config::load(&self.paths)?;
        let today = id::today();
        let mut read = String::new();
        {
            let mirror = self.mirror(&config)?;
            let _lock = self.mirror_lock();
            mirror.ensure()?;
            mirror.edit_message(id, &name, &format!("inbox: seen {name}"), |content| {
                read = content.to_string();
                Ok(mark_seen(content, &today))
            })?;
        }
        let mut m = parse(id, &name, &read);
        m.seen.get_or_insert(today);
        Ok(Reply::Inbox {
            messages: vec![m],
            warnings: vec![],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_files() {
        let file = "---\nfrom: a-k3fq\ndate: 2026-11-27 14:32\nre: z4n4/2026-11-27-0910-georg\n---\nIt works.\n";
        let m = parse("b-z4n4", "2026-11-27-1432-k3fq", file);
        assert_eq!(
            (
                m.from.as_str(),
                m.date.as_str(),
                m.re.as_deref(),
                m.seen.as_deref()
            ),
            (
                "a-k3fq",
                "2026-11-27 14:32",
                Some("z4n4/2026-11-27-0910-georg"),
                None
            )
        );
        assert_eq!(m.text, "It works.\n");
        assert_eq!(m.reference(), "z4n4/2026-11-27-1432-k3fq");

        let seen = mark_seen(file, "2026-11-28").unwrap();
        assert!(
            seen.ends_with("seen: 2026-11-28\n---\nIt works.\n"),
            "{seen}"
        );
        assert_eq!(
            parse("b-z4n4", "x", &seen).seen.as_deref(),
            Some("2026-11-28")
        );
        assert_eq!(mark_seen(&seen, "2026-11-29"), None, "seen once");

        // by hand, without a front matter: all text, and seen all the same
        let m = parse("b-z4n4", "note", "just text\n");
        assert_eq!((m.from.as_str(), m.text.as_str()), ("", "just text\n"));
        let seen = mark_seen("just text\n", "2026-11-28").unwrap();
        assert_eq!(seen, "---\nseen: 2026-11-28\n---\njust text\n");
        assert_eq!(parse("b-z4n4", "note", &seen).text, "just text\n");

        // values YAML reads as numbers are text all the same, and such a message can be
        // marked seen (it stayed unseen for good)
        let file = message_file("1000", "2026-11-27 14:32", Some("42"), "hi");
        let m = parse("b-z4n4", "x", &file);
        assert_eq!(
            (m.from.as_str(), m.re.as_deref(), m.text.as_str()),
            ("1000", Some("42"), "hi\n")
        );
        let m = parse("b-z4n4", "x", "---\nfrom: georg\nre: 42\n---\nhi\n");
        assert_eq!((m.from.as_str(), m.re.as_deref()), ("georg", Some("42")));
        let seen = mark_seen("---\nfrom: georg\nre: 42\n---\nhi\n", "2026-11-28").unwrap();
        assert_eq!(
            parse("b-z4n4", "x", &seen).seen.as_deref(),
            Some("2026-11-28")
        );
        assert_eq!(mark_seen(&seen, "2026-11-29"), None, "seen once");
        // what send writes for an ordinary message reads as the plan shows it
        assert_eq!(
            message_file(
                "a-k3fq",
                "2026-11-27 14:32",
                Some("z4n4/2026-11-27-0910-georg"),
                "x"
            ),
            "---\nfrom: a-k3fq\ndate: 2026-11-27 14:32\nre: z4n4/2026-11-27-0910-georg\n---\nx\n"
        );
    }

    #[test]
    fn names() {
        let n = |a: &str| message_name("b-z4n4", a);
        assert_eq!(n("2026-11-27-1432-k3fq").unwrap(), "2026-11-27-1432-k3fq");
        assert_eq!(
            n("2026-11-27-1432-k3fq.md").unwrap(),
            "2026-11-27-1432-k3fq"
        );
        assert_eq!(
            n("z4n4/2026-11-27-1432-k3fq").unwrap(),
            "2026-11-27-1432-k3fq"
        );
        assert_eq!(n("b-z4n4/x").unwrap(), "x");
        for bad in ["k3fq/x", "../x", ".x", "", "a b", "z4n4/"] {
            assert!(n(bad).is_err(), "{bad}");
        }
        assert_eq!(sender(Some("Georg")).unwrap(), "georg");
        assert!(sender(None).is_err() && sender(Some("a b")).is_err());
    }
}
