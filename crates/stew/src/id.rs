//! Stew ids: an adjective and an animal joined by a dash (`brisk-otter`), easy to say and to
//! dictate. The lists are petname's (github.com/dustinkirkland/golang-petname, Apache-2.0),
//! keeping the words of 3 to 8 letters. Lowercase, never `t<digits>` (hc's terminal ids),
//! so an id is also the hc machine name, the cell's and the dir's name.

use std::fs::File;
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Result, fail};

/// The words ids are made of, first an adjective, then a noun: 3 to 8 lowercase letters each.
const ADJECTIVES: &str = include_str!("adjectives.txt");
const NOUNS: &str = include_str!("nouns.txt");

/// A fresh id.
pub fn new_id() -> Result<String> {
    let r = random_bytes(8)?;
    let pick = |list: &str, b: &[u8]| {
        let words: Vec<&str> = list.split_whitespace().collect();
        let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        words[n % words.len()].to_string()
    };
    Ok(format!(
        "{}-{}",
        pick(ADJECTIVES, &r[..4]),
        pick(NOUNS, &r[4..])
    ))
}

/// Checks an id given by a caller (it becomes a branch, a dir and an hc machine name).
pub fn check(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--")
        && !(id.starts_with('t') && id.len() > 1 && id[1..].bytes().all(|b| b.is_ascii_digit()));
    if ok {
        Ok(())
    } else {
        Err(fail!("not a stew id: '{id}'"))
    }
}

/// Whether a name has the shape of the ids `new_id` makes: two words of 3 to 8 lowercase
/// letters joined by a dash.
pub fn looks_like(name: &str) -> bool {
    let word = |w: &str| (3..=8).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase());
    name.split_once('-')
        .is_some_and(|(a, b)| word(a) && word(b))
}

pub fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0; n];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| fail!("cannot read /dev/urandom: {e}"))?;
    Ok(buf)
}

/// Today in UTC, `YYYY-MM-DD`.
pub fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    date(secs)
}

/// The UTC date of a unix time (Howard Hinnant's civil-from-days).
pub fn date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        for list in [ADJECTIVES, NOUNS] {
            let words: Vec<&str> = list.split_whitespace().collect();
            assert!(words.len() >= 400, "{}", words.len());
            let unique: std::collections::BTreeSet<&str> = words.iter().copied().collect();
            assert_eq!(unique.len(), words.len(), "a word twice");
            for w in &words {
                assert!(
                    (3..=8).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase()),
                    "{w}"
                );
            }
        }
    }

    #[test]
    fn ids() {
        for _ in 0..50 {
            let id = new_id().unwrap();
            check(&id).unwrap();
            let (a, b) = id.split_once('-').unwrap();
            assert!(ADJECTIVES.split_whitespace().any(|w| w == a), "{id}");
            assert!(NOUNS.split_whitespace().any(|w| w == b), "{id}");
            assert!(looks_like(&id));
        }
        for not in [
            "brisk",
            "brisk-otter-x",
            "a-otter",
            "brisk-0tter",
            "verylongword-otter",
        ] {
            assert!(!looks_like(not), "{not}");
        }
        assert_ne!(new_id().unwrap(), new_id().unwrap());
        for bad in [
            "",
            "T-abcd",
            "t123",
            "a_b",
            "-a",
            "a-",
            "a--b",
            "a/b",
            &"a".repeat(33),
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
        check("brisk-otter").unwrap();
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_763_078_400), "2025-11-14");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_798_675_200), "2026-12-31");
    }
}
