//! The branches a remote has, from one `git ls-remote` at the hub: what `up` asks of each
//! locked remote before anything is made, so one that can't be reached fails first.

use std::collections::BTreeSet;
use std::path::Path;

use crate::error::{Result, fail};
use crate::git::git;

#[derive(Debug, Default, PartialEq)]
pub struct RemoteRefs {
    pub branches: BTreeSet<String>,
}

impl RemoteRefs {
    pub fn parse(out: &str) -> Self {
        let branches = out
            .lines()
            .filter_map(|l| l.split_once('\t')?.1.strip_prefix("refs/heads/"))
            .map(String::from)
            .collect();
        RemoteRefs { branches }
    }

    pub fn has(&self, branch: &str) -> bool {
        self.branches.contains(branch)
    }
}

pub fn ls_remote(remote: &str) -> Result<RemoteRefs> {
    let out = git(Path::new("/"), ["ls-remote", "--", remote, "refs/heads/*"])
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

    #[test]
    fn parse() {
        let r = RemoteRefs::parse("abc\trefs/heads/develop\ndef\trefs/heads/feat/x\n");
        assert!(r.has("feat/x") && r.has("develop") && !r.has("feat"));
        assert_eq!(r.branches.len(), 2);
    }
}
