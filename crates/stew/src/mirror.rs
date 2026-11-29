//! The hub's bare mirror of the notes repo: claiming `stew/<id>` for a new stew, and
//! reading every stew's files in one pass (what status, `up` and the used repos read).
//!
//! Claiming makes a stew's first commit with `commit-tree`, without a checkout, and pushes
//! it only if the branch doesn't exist yet (`--force-with-lease=<ref>:`). A rejected push
//! means the id is taken: another id is tried.

use std::fs;
use std::path::PathBuf;

use crate::error::{Result, fail};
use crate::git::{git, git_ok, git_transfer, git_with};
use crate::id;
use crate::notes::{Meta, parse_lock, parse_meta};
use crate::proto::LockEntry;

/// How many ids to try before giving up.
const CLAIM_ATTEMPTS: usize = 8;

/// The claim commit's author when git has no identity configured.
const IDENTITY: (&str, &str) = ("stew", "stew@localhost");

/// The files of a branch the hub reads.
pub const FILES: [&str; 3] = ["stew.yaml", "stew.lock", "LOG.md"];

pub struct Mirror {
    pub dir: PathBuf,
    pub remote: String,
}

/// A `stew/*` branch as last fetched.
#[derive(Debug, Clone, PartialEq)]
pub struct Branch {
    pub id: String,
    /// Unix time of its last commit.
    pub updated: i64,
    /// `FILES`, each `None` when missing.
    pub files: [Option<String>; 3],
}

impl Branch {
    /// Its `stew.yaml`; none when the branch is not a stew of this model (its `stew.yaml` has
    /// no `state:`: an old stew, ignored everywhere, never migrated).
    pub fn meta(&self) -> Result<Option<Meta>> {
        parse_meta(self.files[0].as_deref().unwrap_or(""))
    }

    /// Its lock, for a command on this stew: an error when it is not a stew of this model.
    pub fn lock(&self) -> Result<Vec<LockEntry>> {
        if self.meta()?.is_none() {
            return Err(fail!(
                "stew/{} is not a stew of this model: its stew.yaml has no `state:`",
                self.id
            ));
        }
        parse_lock(self.files[1].as_deref().unwrap_or(""))
    }
}

pub fn branch(id: &str) -> String {
    format!("refs/heads/stew/{id}")
}

impl Mirror {
    pub fn new(dir: PathBuf, remote: String) -> Self {
        Mirror { dir, remote }
    }

    /// Creates the mirror on first use and points it at the configured remote.
    pub fn ensure(&self) -> Result<()> {
        if !self.dir.join("HEAD").exists() {
            let parent = self.dir.parent().ok_or_else(|| fail!("bad mirror path"))?;
            fs::create_dir_all(parent)?;
            let dir = self.dir.to_string_lossy();
            git(parent, ["init", "--quiet", "--bare", "--", &dir])?;
            git(&self.dir, ["remote", "add", "origin", &self.remote])?;
            git(
                &self.dir,
                [
                    "config",
                    "remote.origin.fetch",
                    "+refs/heads/stew/*:refs/heads/stew/*",
                ],
            )?;
        } else if git(&self.dir, ["config", "--get", "remote.origin.url"])? != self.remote {
            git(&self.dir, ["remote", "set-url", "origin", &self.remote])?;
        }
        Ok(())
    }

    /// Brings every `stew/*` branch up to date with the remote.
    pub fn fetch(&self) -> Result<()> {
        git_transfer(&self.dir, ["fetch", "--quiet", "--prune", "origin"])
            .map(|_| ())
            .map_err(|e| fail!("cannot fetch the notes repo: {e}"))
    }

    /// Claims a fresh id with a first commit of `files` (name, content) and returns it.
    pub fn claim(&self, files: &[(&str, String)], subject: &str) -> Result<String> {
        self.claim_with(files, subject, id::new_id)
    }

    /// `claim`, with the ids to try coming from `next_id`.
    pub fn claim_with(
        &self,
        files: &[(&str, String)],
        subject: &str,
        mut next_id: impl FnMut() -> Result<String>,
    ) -> Result<String> {
        self.ensure()?;
        // a failed fetch fails the push below too, or the push decides
        let _ = self.fetch();
        let commit = self.first_commit(files, subject)?;
        for _ in 0..CLAIM_ATTEMPTS {
            let id = next_id()?;
            id::check(&id)?;
            let refname = branch(&id);
            if git_ok(&self.dir, ["rev-parse", "--verify", "--quiet", &refname]) {
                continue;
            }
            let pushed = git(
                &self.dir,
                [
                    "push",
                    "--porcelain",
                    &format!("--force-with-lease={refname}:"),
                    "origin",
                    &format!("{commit}:{refname}"),
                ],
            );
            match pushed {
                // `*`: the ref is new. Anything else (`=`: the same commit is there) means
                // someone else has the id.
                Ok(out) if out.lines().any(|l| l.starts_with("*\t")) => {
                    git(&self.dir, ["update-ref", &refname, &commit])?;
                    return Ok(id);
                }
                Ok(_) => {}
                Err(e) => {
                    // taken (or raced): the remote has it now; anything else is a real failure
                    let there = git(&self.dir, ["ls-remote", "origin", &refname])?;
                    if there.is_empty() {
                        return Err(fail!("cannot claim stew/{id}: {e}"));
                    }
                }
            }
        }
        Err(fail!("no free id after {CLAIM_ATTEMPTS} tries"))
    }

    fn first_commit(&self, files: &[(&str, String)], subject: &str) -> Result<String> {
        let mut files = files.to_vec();
        files.sort_by_key(|(name, _)| *name);
        let mut tree = String::new();
        for (name, content) in &files {
            let sha = self.write(["hash-object", "-w", "--stdin"], content.as_bytes())?;
            tree.push_str(&format!("100644 blob {sha}\t{name}\n"));
        }
        let tree = self.write(["mktree"], tree.as_bytes())?;
        let out = git_with(
            &self.dir,
            ["commit-tree", &tree, "-m", subject],
            &self.identity(),
            None,
        )?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Writes `stew/<id>`'s `path` (a file of the tool's own: `stew.lock`) as one commit on
    /// the branch's tip as last fetched, pushed only if the remote still has that tip. No
    /// commit when the branch has that content already.
    pub fn commit_file(&self, id: &str, path: &str, content: &str, message: &str) -> Result<()> {
        let refname = branch(id);
        let old = git(&self.dir, ["rev-parse", "--verify", "--quiet", &refname])
            .map_err(|_| fail!("no stew {id} (no branch stew/{id})"))?;
        // a scratch index of the mirror's own (callers hold the mirror lock)
        let index = self.dir.join("stew-index");
        let index_str = index.to_string_lossy().into_owned();
        let env = [("GIT_INDEX_FILE", index_str.as_str())];
        let made = (|| {
            git_with(&self.dir, ["read-tree", &old], &env, None)?;
            let sha = self.write(["hash-object", "-w", "--stdin"], content.as_bytes())?;
            let info = format!("100644,{sha},{path}");
            git_with(
                &self.dir,
                ["update-index", "--add", "--cacheinfo", &info],
                &env,
                None,
            )?;
            let tree = git_with(&self.dir, ["write-tree"], &env, None)?;
            let tree = String::from_utf8_lossy(&tree).trim().to_string();
            if tree == git(&self.dir, ["rev-parse", &format!("{old}^{{tree}}")])? {
                return Ok(None);
            }
            let out = git_with(
                &self.dir,
                ["commit-tree", &tree, "-p", &old, "-m", message],
                &self.identity(),
                None,
            )?;
            Ok::<_, crate::error::Error>(Some(String::from_utf8_lossy(&out).trim().to_string()))
        })();
        let _ = fs::remove_file(&index);
        let Some(commit) = made? else {
            return Ok(());
        };
        git(
            &self.dir,
            [
                "push",
                "--quiet",
                &format!("--force-with-lease={refname}:{old}"),
                "origin",
                &format!("{commit}:{refname}"),
            ],
        )
        .map_err(|e| fail!("cannot push stew/{id} (did it move meanwhile? try again): {e}"))?;
        git(&self.dir, ["update-ref", &refname, &commit])?;
        Ok(())
    }

    /// stew's own author when git has no identity configured.
    fn identity(&self) -> Vec<(&'static str, &'static str)> {
        if git_ok(&self.dir, ["config", "user.name"]) && git_ok(&self.dir, ["config", "user.email"])
        {
            return vec![];
        }
        vec![
            ("GIT_AUTHOR_NAME", IDENTITY.0),
            ("GIT_AUTHOR_EMAIL", IDENTITY.1),
            ("GIT_COMMITTER_NAME", IDENTITY.0),
            ("GIT_COMMITTER_EMAIL", IDENTITY.1),
        ]
    }

    fn write<const N: usize>(&self, args: [&str; N], input: &[u8]) -> Result<String> {
        let out = git_with(&self.dir, args, &[], Some(input))?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Every `stew/*` branch with its files, most recent first, in one `for-each-ref` and
    /// one `cat-file --batch` (no fetch).
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let listing = git(
            &self.dir,
            [
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:lstrip=3) %(committerdate:unix)",
                "refs/heads/stew/",
            ],
        )?;
        let rows: Vec<(&str, i64)> = listing
            .lines()
            .filter_map(|l| {
                let (id, t) = l.split_once(' ')?;
                Some((id, t.parse().unwrap_or(0)))
            })
            .collect();
        if rows.is_empty() {
            return Ok(vec![]);
        }
        let mut input = String::new();
        for (id, _) in &rows {
            for name in FILES {
                input.push_str(&format!("{}:{name}\n", branch(id)));
            }
        }
        let out = git_with(
            &self.dir,
            ["cat-file", "--batch"],
            &[],
            Some(input.as_bytes()),
        )?;
        let mut rest = &out[..];
        let mut all = Vec::new();
        for (id, updated) in rows {
            let mut files: [Option<String>; 3] = Default::default();
            for f in &mut files {
                *f = next_blob(&mut rest)?;
            }
            all.push(Branch {
                id: id.to_string(),
                updated,
                files,
            });
        }
        Ok(all)
    }
}

/// The next object of `cat-file --batch` output: a blob's text, or `None` for a missing
/// one (or one that is not a blob).
fn next_blob(rest: &mut &[u8]) -> Result<Option<String>> {
    let nl = rest
        .iter()
        .position(|&b| b == b'\n')
        .ok_or_else(|| fail!("short cat-file output"))?;
    let header = String::from_utf8_lossy(&rest[..nl]).to_string();
    *rest = &rest[nl + 1..];
    let mut words = header.split(' ');
    match (words.next(), words.next(), words.next()) {
        (Some(_), Some(kind), Some(size)) => {
            let size: usize = size.parse().map_err(|_| fail!("bad cat-file header"))?;
            let body = rest
                .get(..size)
                .ok_or_else(|| fail!("short cat-file output"))?;
            let text = String::from_utf8_lossy(body).into_owned();
            *rest = rest.get(size + 1..).unwrap_or_default();
            Ok((kind == "blob").then_some(text))
        }
        // `<name> missing`
        _ => Ok(None),
    }
}
