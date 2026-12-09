//! Git on the hub, hook-free: no hooks, no fsmonitor, never a prompt (a credential problem
//! fails instead of hanging the daemon), never longer than `TIMEOUT` (a remote that hangs
//! fails instead of holding status, `new` and `up`), or `TRANSFER` for what moves a repo's
//! history (fetches, clones, pushes of the transcripts'). A stalled connection fails sooner:
//! low-speed limits for http, `ConnectTimeout` and keepalives for ssh. The hub's own repos
//! only (the notes mirror, the transcripts) and `ls-remote`; git in clones runs in the box.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::driver::run_command;
use crate::error::{Result, fail};

/// The longest any git call at the hub may take.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// The longest a transfer may take (a large one is slow, not hung).
pub const TRANSFER: Duration = Duration::from_secs(30 * 60);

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
            // under 1 KB/s for 20 s: stalled
            "-c",
            "http.lowSpeedLimit=1000",
            "-c",
            "http.lowSpeedTime=20",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", ssh_command());
    let mut shown = String::from("git");
    for a in args {
        shown.push(' ');
        shown.push_str(&a.as_ref().to_string_lossy());
        cmd.arg(a);
    }
    (cmd, shown)
}

/// ssh as git at the hub runs it (`GIT_SSH_COMMAND`, else `ssh`): never a prompt, a connect
/// that fails within 15 s, a silent server dropped within a minute.
fn ssh_command() -> String {
    let ssh = std::env::var("GIT_SSH_COMMAND")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "ssh".into());
    format!(
        "{ssh} -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
    )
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
    run_git(dir, args, env, input, TIMEOUT)
}

fn run_git<I, S>(
    dir: &Path,
    args: I,
    env: &[(&str, &str)],
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (mut cmd, shown) = command(dir, args);
    cmd.envs(env.iter().copied());
    let (code, out, err) =
        run_command(cmd, input, Some(timeout)).map_err(|e| fail!("{shown} failed: {e}"))?;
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

/// `git` for a transfer: a fetch, clone or push, given `TRANSFER`.
pub fn git_transfer<I, S>(dir: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = run_git(dir, args, &[], None, TRANSFER)?;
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

/// stew's own author for a commit the hub makes in `dir`, for the half of the identity git
/// has not configured there.
pub fn identity(dir: &Path) -> Vec<(&'static str, &'static str)> {
    let mut env = Vec::new();
    if !git_ok(dir, ["config", "user.name"]) {
        env.extend([("GIT_AUTHOR_NAME", "stew"), ("GIT_COMMITTER_NAME", "stew")]);
    }
    if !git_ok(dir, ["config", "user.email"]) {
        env.extend([
            ("GIT_AUTHOR_EMAIL", "stew@localhost"),
            ("GIT_COMMITTER_EMAIL", "stew@localhost"),
        ]);
    }
    env
}
