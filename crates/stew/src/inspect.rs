//! stew's code that runs where a stew lives, through the driver's `exec`: the pushed check
//! (`scripts/inspect.sh`), the clones and the notes hook (`scripts/clone.sh`), and the lock
//! (`scripts/lock.sh`, the hook itself).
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

use crate::driver::{Driver, Status};
use crate::error::{Result, fail};

pub const INSPECT: &str = include_str!("scripts/inspect.sh");
pub const CLONE: &str = include_str!("scripts/clone.sh");
pub const LOCK: &str = include_str!("scripts/lock.sh");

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
    let out = driver.exec(
        id,
        &sh(INSPECT, &args),
        None,
        None,
        false,
        Some(CHECK_TIMEOUT),
    )?;
    match out.status {
        Status::NotRunning => return Err(fail!("stew {id} is not running")),
        Status::NoBox => return Err(fail!("stew {id} is not on its site")),
        Status::Exited(0) => {}
        Status::Exited(_) => {
            return Err(fail!("checking stew {id} failed: {}", out.reason()));
        }
    }
    parse(&out.stdout()).map_err(|e| fail!("checking stew {id}: {e}"))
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
}
