//! stew's code that runs where a stew lives, through the driver's `exec`: the pushed check
//! (`scripts/inspect.sh`), the clones and the notes hook (`scripts/clone.sh`), the lock
//! (`scripts/lock.sh`: what the hook, `stew hook`, runs, and what `down` reads), `stew
//! set`'s commit in `notes/` (`scripts/set.sh`), the clones' state for status
//! (`scripts/repos.sh`), and `stew push` and `pull` (`scripts/sync.sh`).
//!
//! "Everything is pushed" means, in every clone and `notes/`: no uncommitted changes, no
//! untracked files, no stash, and every local branch's tip contained in some remote ref.
//! The check is fail-closed: what it can't verify counts as not pushed. It also counts:
//! anything in the root that is not a repo, tags on no remote, a detached HEAD's commits,
//! linked worktrees, initialized submodules, an operation in progress (rebase, merge, ...),
//! files hidden from `status` (assume-unchanged, skip-worktree outside a sparse checkout),
//! and a remote that is removed with the stew (a local path inside it; any local path in a
//! box). Remote refs are what a fetch into the check's own namespace finds, never the
//! tracking refs. Repos nested in a clone's ignored dirs are not looked for.

use std::time::Duration;

use crate::driver::Driver;
use crate::error::{Result, fail};
use crate::proto::RepoState;

pub const INSPECT: &str = include_str!("scripts/inspect.sh");
pub const CLONE: &str = include_str!("scripts/clone.sh");
pub const LOCK: &str = include_str!("scripts/lock.sh");
pub const SET: &str = include_str!("scripts/set.sh");
pub const REPOS: &str = include_str!("scripts/repos.sh");
pub const SYNC: &str = include_str!("scripts/sync.sh");

/// How long the pushed check may take (it fetches every remote of every clone; a stalled
/// connection fails sooner, inspect.sh sets low-speed limits).
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// What the check found.
#[derive(Debug, Default, PartialEq)]
pub struct Check {
    /// What a `down` would lose.
    pub findings: Vec<String>,
    pub warnings: Vec<String>,
}

/// `sh -c <script> stew <args…>`.
pub fn sh(script: &str, args: &[&str]) -> Vec<String> {
    let mut argv = vec!["sh".to_string(), "-c".into(), script.into(), "stew".into()];
    argv.extend(args.iter().map(|a| a.to_string()));
    argv
}

/// Parses the check's output. It must end with `DONE` and hold nothing else.
pub fn parse(out: &str) -> Result<Check> {
    let mut check = Check::default();
    let mut done = false;
    for line in out.lines() {
        if done {
            return Err(fail!("unexpected output after the end: {line}"));
        }
        let (tag, rest) = line.split_at(line.len().min(2));
        match tag {
            "F " => check.findings.push(rest.to_string()),
            "W " => check.warnings.push(rest.to_string()),
            _ if line == "DONE" => done = true,
            _ => return Err(fail!("unexpected output: {line}")),
        }
    }
    if !done {
        return Err(fail!("it ended early"));
    }
    Ok(check)
}

/// The pushed check of a stew's root, or with `clone` of that clone only (a stopped box is
/// booted for it). An error when the check couldn't run or finish: that means "not
/// verified".
pub fn check(driver: &dyn Driver, id: &str, clone: Option<&str>) -> Result<Check> {
    let local = if driver.sandbox() { "none" } else { "outside" };
    let mut args = vec![local];
    args.extend(clone);
    let out = driver.exec(id, &sh(INSPECT, &args), None, false, Some(CHECK_TIMEOUT))?;
    if !out.ok() {
        return Err(fail!("checking stew {id} failed: {}", out.reason()));
    }
    parse(&out.stdout()).map_err(|e| fail!("checking stew {id}: {e}"))
}

/// Parses `repos.sh`'s output: `C` lines, then `DONE`.
pub fn parse_repos(out: &str) -> Result<Vec<RepoState>> {
    let mut repos = Vec::new();
    let mut done = false;
    for line in out.lines() {
        if done {
            return Err(fail!("unexpected output after the end: {line}"));
        }
        if line == "DONE" {
            done = true;
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let ["C", name, branch, detached, dirty, ahead, upstream, remote] = f[..] else {
            return Err(fail!("unexpected output: {line}"));
        };
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        repos.push(RepoState {
            name: name.into(),
            branch: branch.into(),
            detached: detached == "1",
            dirty: dirty == "1",
            ahead: ahead
                .parse()
                .map_err(|_| fail!("unexpected output: {line}"))?,
            upstream: some(upstream),
            remote: some(remote),
        });
    }
    if !done {
        return Err(fail!("it ended early"));
    }
    Ok(repos)
}

/// How long reading a stew's repo state may take.
pub const REPOS_TIMEOUT: Duration = Duration::from_secs(15);

/// A stew's clones and `notes/` as they are now (never starting it).
pub fn repos(driver: &dyn Driver, id: &str) -> Result<Vec<RepoState>> {
    let out = driver.exec(id, &sh(REPOS, &[]), None, true, Some(REPOS_TIMEOUT))?;
    if !out.ok() {
        return Err(fail!("{}", out.reason()));
    }
    parse_repos(&out.stdout())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_output() {
        let c = parse("F a: x\nF     y\nW w\nDONE\n").unwrap();
        assert_eq!(c.findings, ["a: x", "    y"]);
        assert_eq!(c.warnings, ["w"]);
        assert!(parse("F a: x\n").is_err(), "no DONE");
        assert!(parse("DONE\nmore\n").is_err());
        assert!(
            parse("sh: grep: not found\nDONE\n").is_err(),
            "stray output"
        );
        assert_eq!(parse("DONE\n").unwrap(), Check::default());
    }

    #[test]
    fn parses_repos() {
        let r = parse_repos(
            "C\tapp\tfeature/x\t0\t1\t2\torigin/feature/x\thttps://h/app\nC\tnotes\t5f3c\t1\t0\t0\t\t\nDONE\n",
        )
        .unwrap();
        assert_eq!(
            r,
            [
                RepoState {
                    name: "app".into(),
                    branch: "feature/x".into(),
                    detached: false,
                    dirty: true,
                    ahead: 2,
                    upstream: Some("origin/feature/x".into()),
                    remote: Some("https://h/app".into()),
                },
                RepoState {
                    name: "notes".into(),
                    branch: "5f3c".into(),
                    detached: true,
                    ..RepoState::default()
                },
            ]
        );
        assert!(parse_repos("C\tapp\n").is_err());
        assert!(parse_repos("C\ta\tb\t0\t0\tx\t\t\nDONE\n").is_err());
        assert!(parse_repos("DONE\nC\n").is_err());
        assert_eq!(parse_repos("DONE\n").unwrap(), []);
    }
}
