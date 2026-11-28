//! Git on the hub, hook-free: no hooks, no fsmonitor, never a prompt (a credential problem
//! fails instead of hanging the daemon), never longer than `TIMEOUT` (a remote that hangs
//! fails instead of holding status, `new` and `up`). The hub's own repos only (the notes
//! mirror, the transcripts, the skills) and `ls-remote`; git in clones runs in the box.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::driver::run_command;
use crate::error::{Result, fail};

/// The longest any git call at the hub may take.
pub const TIMEOUT: Duration = Duration::from_secs(120);

fn command<I, S>(dir: &Path, args: I) -> (Command, String)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .env("GIT_TERMINAL_PROMPT", "0");
    let mut shown = String::from("git");
    for a in args {
        shown.push(' ');
        shown.push_str(&a.as_ref().to_string_lossy());
        cmd.arg(a);
    }
    (cmd, shown)
}

/// Runs git in `dir` with extra `env` and optional stdin; returns raw stdout, or an error
/// carrying git's stderr.
pub fn git_with<I, S>(
    dir: &Path,
    args: I,
    env: &[(&str, &str)],
    input: Option<&[u8]>,
) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (mut cmd, shown) = command(dir, args);
    cmd.envs(env.iter().copied());
    let (code, out, err) =
        run_command(cmd, input, Some(TIMEOUT)).map_err(|e| fail!("{shown} failed: {e}"))?;
    if code == 0 {
        Ok(out)
    } else {
        let stderr = String::from_utf8_lossy(&err);
        Err(fail!("{shown} failed: {}", stderr.trim()))
    }
}

/// Runs git in `dir` and returns its trimmed stdout.
pub fn git<I, S>(dir: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = git_with(dir, args, &[], None)?;
    Ok(String::from_utf8_lossy(&out).trim_end().to_string())
}

/// Runs git silently and reports whether it succeeded.
pub fn git_ok<I, S>(dir: &Path, args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (cmd, _) = command(dir, args);
    run_command(cmd, None, Some(TIMEOUT)).is_ok_and(|(code, _, _)| code == 0)
}
