//! What a remote has, from one `git ls-remote --symref` at the hub: its default branch
//! and its branches' commits. Asked before anything is made, so a bad URL fails first.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{Result, fail};
use crate::git::git;

#[derive(Debug, Default, PartialEq)]
pub struct RemoteRefs {
    /// The branch `HEAD` points to, if the remote says.
    pub head: Option<String>,
    /// Each branch's commit.
    pub branches: BTreeMap<String, String>,
}

impl RemoteRefs {
    pub fn parse(out: &str) -> Self {
        let mut refs = RemoteRefs::default();
        for line in out.lines() {
            if let Some(rest) = line.strip_prefix("ref: ") {
                if let Some((target, "HEAD")) = rest.split_once('\t') {
                    refs.head = target.strip_prefix("refs/heads/").map(String::from);
                }
            } else if let Some((sha, name)) = line.split_once('\t')
                && let Some(b) = name.strip_prefix("refs/heads/")
            {
                refs.branches.insert(b.to_string(), sha.to_string());
            }
        }
        refs
    }

    pub fn has(&self, branch: &str) -> bool {
        self.branches.contains_key(branch)
    }

    /// `HEAD`'s branch, else `main`, else `master`.
    pub fn default_branch(&self) -> Option<&str> {
        self.head
            .as_deref()
            .filter(|h| self.has(h))
            .or_else(|| ["main", "master"].into_iter().find(|b| self.has(b)))
    }
}

pub fn ls_remote(remote: &str) -> Result<RemoteRefs> {
    let out = git(
        Path::new("/"),
        [
            "ls-remote",
            "--symref",
            "--",
            remote,
            "HEAD",
            "refs/heads/*",
        ],
    )
    .map_err(|e| fail!("cannot reach {remote}: {e}"))?;
    Ok(RemoteRefs::parse(&out))
}

/// `ls_remote` for every remote, in parallel, each with its own result.
pub fn ls_remotes(remotes: &[&str]) -> Vec<Result<RemoteRefs>> {
    std::thread::scope(|s| {
        let jobs: Vec<_> = remotes
            .iter()
            .map(|r| s.spawn(move || ls_remote(r)))
            .collect();
        jobs.into_iter()
            .map(|j| {
                j.join()
                    .unwrap_or_else(|_| Err(fail!("ls-remote panicked")))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(head: Option<&str>, branches: &[&str]) -> RemoteRefs {
        RemoteRefs {
            head: head.map(String::from),
            branches: branches
                .iter()
                .map(|b| (b.to_string(), "c0ffee".to_string()))
                .collect(),
        }
    }

    #[test]
    fn parse() {
        let out = "ref: refs/heads/develop\tHEAD\nabc\tHEAD\nabc\trefs/heads/develop\ndef\trefs/heads/feat/x\n";
        let r = RemoteRefs::parse(out);
        assert_eq!(r.head.as_deref(), Some("develop"));
        assert_eq!(r.branches["feat/x"], "def");
        assert_eq!(r.branches.len(), 2);
    }

    #[test]
    fn defaults() {
        assert_eq!(
            refs(Some("dev"), &["dev", "main"]).default_branch(),
            Some("dev")
        );
        assert_eq!(
            refs(Some("gone"), &["master", "main"]).default_branch(),
            Some("main")
        );
        assert_eq!(
            refs(None, &["master", "x"]).default_branch(),
            Some("master")
        );
        assert_eq!(refs(None, &["x"]).default_branch(), None);
    }
}
