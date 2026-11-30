//! Agent command lines: stew builds them itself, a few lines per agent, no launcher. The
//! model is passed through as given (every agent calls the flag `--model`), never validated
//! or translated. Permission prompts and accounts are the box's business (bento's presets),
//! never a flag added here: an account chosen for one launch is only `CLAUDE_ACCOUNT` in
//! its env, which the box's `claude` wrapper reads.

use crate::config::Config;
use crate::error::{Result, fail};

/// The agents stew knows how to start.
pub const AGENTS: &[&str] = &["claude", "opencode", "antigravity"];

/// The agent when neither the call nor the config names one.
pub const DEFAULT_AGENT: &str = "claude";

/// What `new --start` gives the agent.
pub const BRIEF_TASK: &str = "Your brief is in notes/BRIEF.md.";

/// What an agent starts as: which agent, its model, and the claude account its env names
/// (never stored: it is the launch's alone).
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub agent: String,
    pub model: Option<String>,
    pub account: Option<String>,
}

/// An account name as bento's claude preset takes it (`claude-<name>`).
pub fn check_account(a: &str) -> Result<()> {
    let ok = a.len() <= 64
        && a.starts_with(|c: char| c.is_ascii_alphanumeric())
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(fail!("'{a}' is not an account name"))
    }
}

/// The env a stew's place gets for `--account`: the box's `claude` reads it.
pub fn account_env(account: Option<&str>) -> Result<Vec<(String, String)>> {
    match account {
        None => Ok(vec![]),
        Some(a) => {
            check_account(a)?;
            Ok(vec![("CLAUDE_ACCOUNT".into(), a.into())])
        }
    }
}

/// What a call ends up with: the call's, else the config's. The config's model goes only
/// with the config's agent (another agent's model names differ).
pub fn choose(
    config: &Config,
    agent: Option<&str>,
    model: Option<&str>,
    account: Option<&str>,
) -> Choice {
    let configured = config.agent.as_deref().unwrap_or(DEFAULT_AGENT);
    let agent = agent.unwrap_or(configured).to_string();
    let model = match model {
        Some(m) => Some(m.to_string()),
        None if agent == configured => config.model.clone(),
        None => None,
    };
    Choice {
        agent,
        model,
        account: account.map(String::from),
    }
}

/// The agent's argv for a task.
pub fn command(c: &Choice, task: &str) -> Result<Vec<String>> {
    if task.trim().is_empty() {
        return Err(fail!("an agent needs a task"));
    }
    // a word an agent's CLI would read as a flag never goes where a value is expected
    if task.starts_with('-') {
        return Err(fail!("a task must not start with '-'"));
    }
    if let Some(m) = &c.model
        && (m.is_empty() || m.starts_with('-') || m.chars().any(char::is_whitespace))
    {
        return Err(fail!("'{m}' is not a model name"));
    }
    // `env CLAUDE_ACCOUNT=<a> <agent> …`: for this launch only, over the cell's own
    let env: Vec<String> = match &c.account {
        Some(a) => {
            check_account(a)?;
            vec!["env".into(), format!("CLAUDE_ACCOUNT={a}")]
        }
        None => vec![],
    };
    let model = c
        .model
        .iter()
        .flat_map(|m| ["--model".to_string(), m.clone()]);
    let argv: Vec<String> = match c.agent.as_str() {
        "claude" => ["claude".to_string()]
            .into_iter()
            .chain(model)
            .chain([task.to_string()])
            .collect(),
        // --standalone: two in one box would collide on the background service's port
        "opencode" => ["opencode".to_string(), "--standalone".into()]
            .into_iter()
            .chain(model)
            .chain(["--prompt".to_string(), task.to_string()])
            .collect(),
        // agy: `-i` starts on the task and stays interactive (`-p` would exit)
        "antigravity" => ["agy".to_string()]
            .into_iter()
            .chain(model)
            .chain(["-i".to_string(), task.to_string()])
            .collect(),
        other => {
            return Err(fail!(
                "unknown agent '{other}' (agents: {})",
                AGENTS.join(", ")
            ));
        }
    };
    Ok(env.into_iter().chain(argv).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn command(agent: &str, model: Option<&str>, task: &str) -> Result<Vec<String>> {
        super::command(
            &Choice {
                agent: agent.into(),
                model: model.map(String::from),
                account: None,
            },
            task,
        )
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            command("claude", None, "do x").unwrap(),
            v(&["claude", "do x"])
        );
        assert_eq!(
            command("claude", Some("opus"), "do x").unwrap(),
            v(&["claude", "--model", "opus", "do x"])
        );
        assert_eq!(
            command("opencode", None, "t").unwrap(),
            v(&["opencode", "--standalone", "--prompt", "t"])
        );
        assert_eq!(
            command("opencode", Some("anthropic/claude-sonnet-4-5"), "t").unwrap(),
            v(&[
                "opencode",
                "--standalone",
                "--model",
                "anthropic/claude-sonnet-4-5",
                "--prompt",
                "t"
            ])
        );
        assert_eq!(
            command("antigravity", None, "t").unwrap(),
            v(&["agy", "-i", "t"])
        );
        assert_eq!(
            command("antigravity", Some("gemini-4-neon-high"), "t").unwrap(),
            v(&["agy", "--model", "gemini-4-neon-high", "-i", "t"])
        );
        // a prompt with quotes, newlines and shell words stays one argument
        let task = "it's \"x\"\n$(rm -rf /) `y`";
        assert_eq!(command("claude", None, task).unwrap()[1], task);
        for bad in ["", "  ", "--dangerously-skip-permissions", "-p"] {
            assert!(command("claude", None, bad).is_err(), "{bad:?}");
        }
        for bad in ["", "-x", "a b"] {
            assert!(command("claude", Some(bad), "t").is_err(), "{bad:?}");
        }
        assert!(command("sh", None, "t").is_err());
    }

    #[test]
    fn an_account_is_the_launchs_env() {
        let with = |agent: &str, account: &str| {
            super::command(
                &Choice {
                    agent: agent.into(),
                    model: Some("fable".into()),
                    account: Some(account.into()),
                },
                "t",
            )
        };
        assert_eq!(
            with("claude", "work").unwrap(),
            v(&[
                "env",
                "CLAUDE_ACCOUNT=work",
                "claude",
                "--model",
                "fable",
                "t"
            ])
        );
        assert_eq!(
            with("antigravity", "work").unwrap()[..3],
            v(&["env", "CLAUDE_ACCOUNT=work", "agy"])
        );
        for bad in ["", "-x", "a b", "a=b", "../x", "a;b"] {
            assert!(with("claude", bad).is_err(), "{bad:?}");
            assert!(account_env(Some(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(
            account_env(Some("work-2")).unwrap(),
            vec![("CLAUDE_ACCOUNT".to_string(), "work-2".to_string())]
        );
        assert!(account_env(None).unwrap().is_empty());
    }

    #[test]
    fn choosing() {
        let am = |c: Choice| (c.agent, c.model);
        let choose = |c: &Config, a, m| choose(c, a, m, None);
        let s = |x: &str| Some(x.to_string());
        let cfg: Config = serde_yaml::from_str("agent: opencode\nmodel: m1\n").unwrap();
        assert_eq!(am(choose(&cfg, None, None)), ("opencode".into(), s("m1")));
        assert_eq!(
            am(choose(&cfg, Some("claude"), None)),
            ("claude".into(), None)
        );
        assert_eq!(
            am(choose(&cfg, Some("opencode"), Some("m2"))),
            ("opencode".into(), s("m2"))
        );
        assert_eq!(
            am(choose(&Config::default(), None, None)),
            ("claude".into(), None)
        );
    }
}
