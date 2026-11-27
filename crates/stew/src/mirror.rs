//! The hub's bare mirror of the artifacts repo: claiming `stew/<id>`, what `ls` reads,
//! changing the stew.yaml of a stew that is on no site (done, link, needs), and stews'
//! inboxes (`inbox/` on their branches: messages added, marked seen).
//!
//! Claiming makes a stew's first commit (`stew.yaml`, `README.md`, `LOG.md`, and `BRIEF.md`
//! with a brief) with
//! `commit-tree`, without a checkout, and pushes it only if the branch doesn't exist yet
//! (`--force-with-lease=<ref>:`). A rejected push means the id is taken: retry with new
//! random chars, as for an id whose short form (its random part) another stew has. A creation that fails later leaves the branch as its record.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use stew_proto::{StewMeta, Tracked};

use crate::error::{Result, fail};
use crate::git::{git, git_ok, git_with};
use crate::{id, readme};

/// How many ids to try before giving up.
const CLAIM_ATTEMPTS: usize = 8;

/// How many times an inbox commit is made again on a tip that moved under it.
const PUSH_ATTEMPTS: usize = 5;

/// The claim commit's author when git has no identity configured.
const IDENTITY: (&str, &str) = ("stew", "stew@localhost");

pub struct Mirror {
    pub dir: PathBuf,
    pub remote: String,
}

pub fn branch(id: &str) -> String {
    format!("refs/heads/stew/{id}")
}

pub fn meta_yaml(meta: &StewMeta) -> String {
    serde_yaml::to_string(meta).expect("StewMeta serializes")
}

pub fn parse_meta(text: &str) -> Result<StewMeta> {
    serde_yaml::from_str(text).map_err(|e| fail!("stew.yaml: {e}"))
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
        } else if git(&self.dir, ["remote", "get-url", "origin"])? != self.remote {
            git(&self.dir, ["remote", "set-url", "origin", &self.remote])?;
        }
        Ok(())
    }

    /// Brings every `stew/*` branch up to date with the remote.
    pub fn fetch(&self) -> Result<()> {
        git(&self.dir, ["fetch", "--quiet", "--prune", "origin"])
            .map(|_| ())
            .map_err(|e| fail!("cannot fetch the artifacts repo: {e}"))
    }

    /// Claims a fresh id for `meta` (its `id` is replaced) and returns it.
    pub fn claim(&self, meta: &StewMeta, brief: Option<&str>) -> Result<String> {
        self.claim_with(meta, brief, || id::new_id(&meta.title))
    }

    /// `claim`, with the ids to try coming from `next_id`.
    pub fn claim_with(
        &self,
        meta: &StewMeta,
        brief: Option<&str>,
        mut next_id: impl FnMut() -> Result<String>,
    ) -> Result<String> {
        self.ensure()?;
        // the short forms in use, as fresh as can be (a failed fetch fails the push below
        // too, or the push decides)
        let _ = self.fetch();
        let taken: BTreeSet<String> = self
            .ids()?
            .iter()
            .map(|i| id::suffix(i).to_string())
            .collect();
        for _ in 0..CLAIM_ATTEMPTS {
            let id = next_id()?;
            id::check(&id)?;
            let refname = branch(&id);
            if taken.contains(id::suffix(&id))
                || git_ok(&self.dir, ["rev-parse", "--verify", "--quiet", &refname])
            {
                continue;
            }
            let meta = StewMeta {
                id: id.clone(),
                ..meta.clone()
            };
            let commit = self.first_commit(&meta, brief)?;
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
                // `*`: the ref is new. Anything else (`=`: an identical commit is already
                // there, same title in the same second) means someone else has the id.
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

    fn first_commit(&self, meta: &StewMeta, brief: Option<&str>) -> Result<String> {
        let mut tree = String::new();
        let mut files = vec![
            ("stew.yaml", meta_yaml(meta)),
            ("README.md", readme::initial_readme(meta)),
            ("LOG.md", readme::initial_log(meta)),
        ];
        if let Some(b) = brief {
            files.push(("BRIEF.md", b.to_string()));
        }
        files.sort_by_key(|(name, _)| *name);
        for (name, content) in &files {
            let sha = self.write(["hash-object", "-w", "--stdin"], content.as_bytes())?;
            tree.push_str(&format!("100644 blob {sha}\t{name}\n"));
        }
        let tree = self.write(["mktree"], tree.as_bytes())?;
        let subject = format!("created: {}", meta.title);
        let out = git_with(
            &self.dir,
            ["commit-tree", &tree, "-m", &subject],
            &self.identity(),
            None,
        )?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Changes the stew.yaml of a stew that is on no site, on its branch itself: `edit`
    /// changes it and returns a LOG.md line (empty: none), one commit (`message`) on the
    /// branch's tip, pushed only if the remote still has that tip (`--force-with-lease`).
    /// Fetches first.
    pub fn update(
        &self,
        id: &str,
        message: &str,
        edit: impl FnOnce(&mut StewMeta) -> Result<String>,
    ) -> Result<()> {
        self.fetch()?;
        let (refname, old) = self.tip(id)?;
        let mut meta = parse_meta(&git(&self.dir, ["show", &format!("{old}:stew.yaml")])?)?;
        if meta.id != id {
            return Err(fail!("stew/{id}: its stew.yaml names {}", meta.id));
        }
        let line = edit(&mut meta)?;
        let mut files = vec![("stew.yaml".to_string(), meta_yaml(&meta))];
        if !line.is_empty() {
            let mut log = git(&self.dir, ["show", &format!("{old}:LOG.md")]).unwrap_or_default();
            if !log.is_empty() && !log.ends_with('\n') {
                log.push('\n');
            }
            log.push_str(&format!("{line}\n"));
            files.push(("LOG.md".into(), log));
        }
        let commit = self.commit_on(&old, &files, message)?;
        self.push_tip(&refname, &old, &commit)
            .map_err(|e| fail!("cannot push '{message}' of stew/{id}: {e}"))
    }

    /// Adds `inbox/<stem>.md` (`-2`, `-3`, … when that name is taken) to `stew/<id>` and
    /// returns the name used. Messages only add files, so a tip that moved meanwhile (the
    /// stew pushing its notes, another message) is fetched and the file added on it again.
    pub fn add_message(&self, id: &str, stem: &str, content: &str) -> Result<String> {
        let mut used = String::new();
        self.commit_retrying(id, &format!("inbox: {stem}"), |old| {
            let taken = self.inbox_names(old)?;
            used = (1..)
                .map(|n| match n {
                    1 => stem.to_string(),
                    n => format!("{stem}-{n}"),
                })
                .find(|n| !taken.contains(n))
                .expect("a free name");
            Ok(vec![(format!("inbox/{used}.md"), content.to_string())])
        })?;
        Ok(used)
    }

    /// Rewrites `inbox/<name>.md` on `stew/<id>` with what `edit` makes of it; `None` from
    /// `edit` commits nothing. Retried on a tip that moved, as `add_message`.
    pub fn edit_message(
        &self,
        id: &str,
        name: &str,
        message: &str,
        mut edit: impl FnMut(&str) -> Result<Option<String>>,
    ) -> Result<()> {
        let path = format!("inbox/{name}.md");
        self.commit_retrying(id, message, |old| {
            let text = self
                .file(&format!("{old}:{path}"))
                .map_err(|_| fail!("no message {name} in {id}'s inbox"))?;
            Ok(match edit(&text)? {
                Some(new) => vec![(path.clone(), new)],
                None => vec![],
            })
        })
    }

    /// The files in `inbox/` on `stew/<id>` as last fetched, by name (without `.md`), in
    /// name order (so in date order).
    pub fn inbox(&self, id: &str) -> Result<Vec<(String, String)>> {
        let (_, tip) = self.tip(id)?;
        let mut out = Vec::new();
        for name in self.inbox_names(&tip)? {
            let text = self.file(&format!("{tip}:inbox/{name}.md"))?;
            out.push((name, text));
        }
        Ok(out)
    }

    /// A file at `<commit>:<path>`, as it is.
    fn file(&self, spec: &str) -> Result<String> {
        let out = git_with(&self.dir, ["cat-file", "blob", spec], &[], None)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// The names of the `.md` files in `inbox/` at `commit`, sorted.
    fn inbox_names(&self, commit: &str) -> Result<Vec<String>> {
        let out = git(
            &self.dir,
            ["ls-tree", "--name-only", &format!("{commit}:inbox")],
        )
        .unwrap_or_default();
        let mut names: Vec<String> = out
            .lines()
            .filter_map(|l| l.strip_suffix(".md"))
            .map(String::from)
            .collect();
        names.sort();
        Ok(names)
    }

    /// One commit on `stew/<id>`'s tip: `make` gets the tip and returns the files to write
    /// (none: no commit). A rejected push whose tip moved meanwhile is made again on the new
    /// one; one that did not move is the error. Fetches first.
    fn commit_retrying(
        &self,
        id: &str,
        message: &str,
        mut make: impl FnMut(&str) -> Result<Vec<(String, String)>>,
    ) -> Result<()> {
        for _ in 0..PUSH_ATTEMPTS {
            self.fetch()?;
            let (refname, old) = self.tip(id)?;
            let files = make(&old)?;
            if files.is_empty() {
                return Ok(());
            }
            let commit = self.commit_on(&old, &files, message)?;
            if let Err(e) = self.push_tip(&refname, &old, &commit) {
                self.fetch()?;
                if self.tip(id)?.1 == old {
                    return Err(fail!("cannot push '{message}' to stew/{id}: {e}"));
                }
            } else {
                return Ok(());
            }
        }
        Err(fail!(
            "stew/{id} kept moving: '{message}' not pushed after {PUSH_ATTEMPTS} tries"
        ))
    }

    /// `stew/<id>`'s ref and the commit it is at.
    fn tip(&self, id: &str) -> Result<(String, String)> {
        let refname = branch(id);
        let old = git(&self.dir, ["rev-parse", "--verify", "--quiet", &refname])
            .map_err(|_| fail!("no tracked stew {id}"))?;
        Ok((refname, old))
    }

    /// A commit on `old` whose tree is `old`'s with `files` (paths, nested ones too) written.
    fn commit_on(&self, old: &str, files: &[(String, String)], message: &str) -> Result<String> {
        // a scratch index of the mirror's own (callers hold the mirror lock)
        let index = self.dir.join("stew-index");
        let index_str = index.to_string_lossy().into_owned();
        let env = [("GIT_INDEX_FILE", index_str.as_str())];
        let made = (|| {
            git_with(&self.dir, ["read-tree", old], &env, None)?;
            for (path, content) in files {
                let sha = self.write(["hash-object", "-w", "--stdin"], content.as_bytes())?;
                git_with(
                    &self.dir,
                    [
                        "update-index",
                        "--add",
                        "--cacheinfo",
                        &format!("100644,{sha},{path}"),
                    ],
                    &env,
                    None,
                )?;
            }
            let tree = git_with(&self.dir, ["write-tree"], &env, None)?;
            let tree = String::from_utf8_lossy(&tree).trim().to_string();
            let out = git_with(
                &self.dir,
                ["commit-tree", &tree, "-p", old, "-m", message],
                &self.identity(),
                None,
            )?;
            Ok(String::from_utf8_lossy(&out).trim().to_string())
        })();
        let _ = fs::remove_file(&index);
        made
    }

    /// Pushes `commit` to `refname` only if the remote still has it at `old`, then moves
    /// the mirror's ref.
    fn push_tip(&self, refname: &str, old: &str, commit: &str) -> Result<()> {
        git(
            &self.dir,
            [
                "push",
                "--quiet",
                &format!("--force-with-lease={refname}:{old}"),
                "origin",
                &format!("{commit}:{refname}"),
            ],
        )?;
        git(&self.dir, ["update-ref", refname, commit])?;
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

    /// The `from` in the claim commit (the branch's only root) of `stew/<id>`: fixed when
    /// the daemon claimed the id, so a later push onto the branch doesn't change it. `None`
    /// when the branch has no single root whose `stew.yaml` names this id.
    pub fn claimed_from(&self, id: &str) -> Result<Option<String>> {
        let roots = git(
            &self.dir,
            ["rev-list", "--max-parents=0", &branch(id), "--"],
        )?;
        let mut roots = roots.lines();
        let (Some(root), None) = (roots.next(), roots.next()) else {
            return Ok(None);
        };
        let Ok(text) = git(&self.dir, ["show", &format!("{root}:stew.yaml")]) else {
            return Ok(None);
        };
        Ok(parse_meta(&text)
            .ok()
            .filter(|m| m.id == id)
            .and_then(|m| m.from))
    }

    /// Tracked stews, most recent first: the open ones (not done), with `closed` the done
    /// ones too. With `search`, those of either kind whose id, title or any notes file contains
    /// it (case-insensitive). Unreadable `stew.yaml` files are skipped with a warning.
    pub fn tracked(
        &self,
        search: Option<&str>,
        closed: bool,
    ) -> Result<(Vec<Tracked>, Vec<String>)> {
        let search = search.map(str::trim).filter(|t| !t.is_empty());
        let (mut out, warnings) =
            self.load(|meta| search.is_some() || closed || !meta.is_done())?;
        if let Some(term) = search {
            let lower = term.to_lowercase();
            let hit = |t: &Tracked| {
                t.meta.id.contains(&lower) || t.meta.title.to_lowercase().contains(&lower)
            };
            let rest: Vec<&str> = out
                .iter()
                .filter(|t| !hit(t))
                .map(|t| t.meta.id.as_str())
                .collect();
            let in_notes = self.grep(term, &rest)?;
            out.retain(|t| hit(t) || in_notes.contains(&t.meta.id));
        }
        Ok((out, warnings))
    }

    /// The ids of every `stew/*` branch the mirror has (no fetch).
    pub fn ids(&self) -> Result<Vec<String>> {
        let out = git(
            &self.dir,
            [
                "for-each-ref",
                "--format=%(refname:lstrip=3)",
                "refs/heads/stew/",
            ],
        )?;
        Ok(out.lines().map(String::from).collect())
    }

    /// Every tracked stew, open or done, most recent first.
    pub fn every(&self) -> Result<(Vec<Tracked>, Vec<String>)> {
        self.load(|_| true)
    }

    /// The tracked stews `keep` accepts, most recent first, with warnings for unreadable
    /// `stew.yaml` files.
    fn load(&self, keep: impl Fn(&StewMeta) -> bool) -> Result<(Vec<Tracked>, Vec<String>)> {
        let listing = git(
            &self.dir,
            [
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:lstrip=3) %(committerdate:unix) %(contents:subject)",
                "refs/heads/stew/",
            ],
        )?;
        let rows: Vec<(&str, i64, &str)> = listing
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(3, ' ');
                Some((
                    f.next()?,
                    f.next()?.parse().unwrap_or(0),
                    f.next().unwrap_or(""),
                ))
            })
            .collect();
        let ids: Vec<&str> = rows.iter().map(|(id, _, _)| *id).collect();
        let files = self.read_files(&ids, &["stew.yaml", "README.md"])?;
        let mut warnings = Vec::new();
        let mut out = Vec::new();
        for ((id, updated, subject), mut found) in rows.iter().zip(files) {
            let readme = found.pop().flatten();
            let meta = match found.pop().flatten() {
                Some(text) => parse_meta(&text),
                None => Err(fail!("no stew.yaml")),
            };
            // a branch speaks only for its own id: a `stew.yaml` copied (or pushed) into
            // another branch never stands in for the stew it names
            let meta = match meta {
                Ok(m) if m.id != *id => {
                    warnings.push(format!("stew/{id}: its stew.yaml names {} (skipped)", m.id));
                    continue;
                }
                Ok(m) => m,
                Err(e) => {
                    warnings.push(format!("stew/{id}: {e}"));
                    continue;
                }
            };
            if !keep(&meta) {
                continue;
            }
            out.push(Tracked {
                meta,
                updated: *updated,
                subject: subject.to_string(),
                readme: readme.unwrap_or_default(),
            });
        }
        Ok((out, warnings))
    }

    /// For each id, each of `names` on its branch (`None` when missing), in one
    /// `cat-file --batch`.
    fn read_files(&self, ids: &[&str], names: &[&str]) -> Result<Vec<Vec<Option<String>>>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = String::new();
        for id in ids {
            for name in names {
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
        for _ in ids {
            let mut files = Vec::new();
            for _ in names {
                let nl = rest
                    .iter()
                    .position(|&b| b == b'\n')
                    .ok_or_else(|| fail!("short cat-file output"))?;
                let header = String::from_utf8_lossy(&rest[..nl]).to_string();
                rest = &rest[nl + 1..];
                let mut words = header.split(' ');
                match (words.next(), words.next(), words.next()) {
                    (Some(_), Some("blob"), Some(size)) => {
                        let size: usize = size.parse().map_err(|_| fail!("bad cat-file header"))?;
                        let body = rest
                            .get(..size)
                            .ok_or_else(|| fail!("short cat-file output"))?;
                        files.push(Some(String::from_utf8_lossy(body).into_owned()));
                        rest = rest.get(size + 1..).unwrap_or_default();
                    }
                    // `<name> missing`, or not a blob
                    (Some(_), Some(_), Some(size)) => {
                        let size: usize = size.parse().unwrap_or(0);
                        rest = rest.get(size + 1..).unwrap_or_default();
                        files.push(None);
                    }
                    _ => files.push(None),
                }
            }
            all.push(files);
        }
        Ok(all)
    }

    /// The ids (of those given) whose notes contain `term`.
    fn grep(&self, term: &str, ids: &[&str]) -> Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        for chunk in ids.chunks(200) {
            let mut args: Vec<String> = ["grep", "-l", "-I", "-i", "-F", "-e", term]
                .map(String::from)
                .to_vec();
            args.extend(chunk.iter().map(|id| branch(id)));
            args.push("--".into());
            // exit 1 means no match
            let Ok(out) = git(&self.dir, &args) else {
                continue;
            };
            for line in out.lines() {
                if let Some(id) = line
                    .strip_prefix("refs/heads/stew/")
                    .and_then(|l| l.split(':').next())
                {
                    found.insert(id.to_string());
                }
            }
        }
        Ok(found)
    }
}
