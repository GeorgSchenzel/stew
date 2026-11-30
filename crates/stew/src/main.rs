use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;

use clap::{Parser, Subcommand};
use stew::daemon::{self, Door, Hub};
use stew::error::{Error, Result};
use stew::paths::Paths;
use stew::proto::{Call, Reply, Request};
use stew::show::{self, printable};

/// Stews: pieces of work as notes branches, placed in a box or on the host. The same CLI
/// on the host and in a stew (where it talks to `STEW_HUB` and knows its stew from its
/// `notes/` branch).
#[derive(Parser)]
#[command(name = "stew", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// A new stew: an id and its notes branch, placed unless --backlog; prints its id
    New {
        /// URLs, or names of repos a stew has used (`stew repo ls`)
        repos: Vec<String>,
        #[arg(long)]
        title: Option<String>,
        /// A file (`-`: stdin) that becomes its notes/BRIEF.md
        #[arg(long)]
        brief: Option<String>,
        /// Only the branch: not placed anywhere (state backlog)
        #[arg(long, conflicts_with_all = ["site", "start"])]
        backlog: bool,
        /// Where it is placed (default: the stew this runs in, else the config's `default_site`)
        #[arg(long)]
        site: Option<String>,
        /// Start an agent on the brief
        #[arg(long, requires = "brief")]
        start: bool,
        /// The agent for --start (claude, opencode, antigravity; default from config.yaml)
        #[arg(long, requires = "start")]
        agent: Option<String>,
        /// Its model, passed through as --model
        #[arg(long, requires = "start")]
        model: Option<String>,
        /// The claude account of everything in the stew (CLAUDE_ACCOUNT in its cell's env;
        /// never stored: gone after `down`)
        #[arg(long, conflicts_with = "backlog")]
        account: Option<String>,
    },
    /// Place a stew on a site from its lock (placed already: start and reconnect it)
    Up {
        id: String,
        #[arg(long)]
        site: Option<String>,
    },
    /// Take a stew off its site, once everything in it is pushed and its sessions exported
    Down {
        id: String,
        /// Even what is not pushed (it is lost)
        #[arg(long)]
        force: bool,
        /// Close it: its state becomes done, with the last lock
        #[arg(long)]
        done: bool,
    },
    /// Set a key of a stew's stew.yaml: `state=` backlog, active, done or deleted (hidden
    /// from the board; refused while it is placed)
    Set {
        id: String,
        #[arg(value_name = "KEY=VALUE")]
        pair: String,
    },
    /// Push the branch each clone and notes/ of a stew that is up is on (one without an
    /// upstream: under its own name, its upstream set); never forced
    Push { id: String },
    /// Fetch and fast-forward the branch each clone and notes/ of a stew that is up is on
    Pull { id: String },
    /// A stew's repos: add, drop; the repos stews have used
    Repo {
        #[command(subcommand)]
        cmd: RepoCmd,
    },
    /// Start an agent in a placed stew on a task; prints its address
    Agent {
        id: String,
        /// claude, opencode, antigravity (default from config.yaml)
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        model: Option<String>,
        /// The claude account of this agent (CLAUDE_ACCOUNT in its env), over the stew's
        #[arg(long)]
        account: Option<String>,
        task: String,
    },
    /// The board: every stew by state, with its placement; with an id, that stew in full
    Status {
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// A shell in a placed stew
    Enter { id: String },
    /// Run a command in a placed stew, in its root, with stdin
    Exec {
        id: String,
        /// Fail on a stopped box instead of starting it
        #[arg(long)]
        no_start: bool,
        /// A pty (needs a TTY)
        #[arg(short = 't', long)]
        tty: bool,
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
    /// Export every site's agent sessions to the transcripts repo (commits daily)
    Export {
        /// Commit and push now
        #[arg(long)]
        push: bool,
    },
    /// Start and connect every placed stew again (a stopped box with placed stews boots), and
    /// forget the machines of stews placed nowhere (systemd runs it at login)
    Reconnect,
    /// The pre-commit hook of a stew's notes/ clone (git runs it): stew.lock into the commit
    Hook,
    /// The hub's daemon (systemd starts it, on its sockets; in tests, in the foreground)
    Daemon {
        /// Listen here instead of ~/.local/state/stew/stew.sock (or systemd's sockets)
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Listen here too, for the boxes of a site: what they ask is on that site
        #[arg(long, value_name = "SITE=PATH")]
        box_socket: Vec<String>,
    },
}

#[derive(Subcommand)]
enum RepoCmd {
    /// Clone a repo (a URL, or the name of one a stew has used) into a placed stew: `repo
    /// add <id> <repo>`, or in a stew `repo add <repo>`
    Add {
        #[arg(num_args = 1..=2, required = true, value_names = ["ID", "REPO"])]
        args: Vec<String>,
    },
    /// Take a repo (its clone's name in the lock) out of a stew, placed or not: `repo drop
    /// <id> <repo>`, or in a stew `repo drop <repo>`
    Drop {
        #[arg(num_args = 1..=2, required = true, value_names = ["ID", "REPO"])]
        args: Vec<String>,
        /// Even with unpushed work in its clone (it is lost)
        #[arg(long)]
        force: bool,
    },
    /// The repos stews have used (from their locks): names `new` and `repo add` take
    Ls,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("stew: {e}");
            ExitCode::from(e.exit_code() as u8)
        }
    }
}

fn run(cli: Cli) -> Result<u8> {
    let paths = Paths::from_env()?;
    match cli.cmd {
        Cmd::Hook => {
            use std::os::unix::process::CommandExt;
            // a stew.yaml that does not read takes the stew off the board: not committed
            let staged = Command::new("git")
                .args(["show", ":stew.yaml"])
                .stderr(Stdio::null())
                .output()?;
            if staged.status.success() {
                let text = String::from_utf8_lossy(&staged.stdout);
                if let Err(e) = stew::notes::parse_meta(&text) {
                    eprintln!(
                        "stew: not committed: {e} (a value with `: ` or `#` in it needs quotes)"
                    );
                    return Ok(1);
                }
            }
            let e = Command::new("sh")
                .args(["-c", stew::inspect::LOCK, "stew"])
                .exec();
            Err(Error::Fail(format!("cannot run sh: {e}")))
        }
        Cmd::Daemon { socket, box_socket } => {
            let activated = daemon::activated();
            let given = socket.is_some() || !box_socket.is_empty();
            let listeners = if activated.is_empty() || given {
                let host = socket.clone().unwrap_or_else(|| paths.socket());
                let mut l = vec![(daemon::bind(&host)?, Door::Host)];
                for b in &box_socket {
                    let (site, path) = b
                        .split_once('=')
                        .ok_or_else(|| Error::Fail(format!("--box-socket {b}: not SITE=PATH")))?;
                    l.push((daemon::bind(Path::new(path))?, Door::Box(site.into())));
                }
                l
            } else {
                activated
            };
            let socket = socket.unwrap_or_else(|| paths.socket());
            let hub = Arc::new(Hub::open(paths, socket));
            daemon::serve(hub, listeners)?;
            Ok(0)
        }
        Cmd::New {
            repos,
            title,
            brief,
            backlog,
            site,
            start,
            agent,
            model,
            account,
        } => {
            let brief = brief.map(|f| read_brief(&f)).transpose()?;
            let call_ = Call::New {
                repos,
                title,
                brief,
                backlog,
                site,
                start,
                agent,
                model,
                account,
            };
            match call(&paths, call_)? {
                Reply::Created {
                    id,
                    agent,
                    warnings,
                } => {
                    warn(&warnings);
                    if let Some(a) = agent {
                        eprintln!("stew: agent {a}");
                    }
                    println!("{id}");
                    Ok(0)
                }
                r => unexpected(r),
            }
        }
        Cmd::Up { id, site } => done(call(&paths, Call::Up { id, site })?),
        Cmd::Reconnect => done(call(&paths, Call::Reconnect)?),
        Cmd::Down {
            id,
            force,
            done: close,
        } => done(call(
            &paths,
            Call::Down {
                id,
                force,
                done: close,
            },
        )?),
        Cmd::Set { id, pair } => {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| Error::Fail(format!("{pair}: not KEY=VALUE (`state=done`)")))?;
            let (key, value) = (key.into(), value.into());
            done(call(&paths, Call::Set { id, key, value })?)
        }
        Cmd::Push { id } => synced(call(&paths, Call::Push { id })?),
        Cmd::Pull { id } => synced(call(&paths, Call::Pull { id })?),
        Cmd::Repo {
            cmd: RepoCmd::Add { mut args },
        } => {
            let repo = args.pop().unwrap_or_default();
            done(call(
                &paths,
                Call::RepoAdd {
                    id: args.pop(),
                    repo,
                },
            )?)
        }
        Cmd::Repo {
            cmd: RepoCmd::Drop { mut args, force },
        } => {
            let repo = args.pop().unwrap_or_default();
            done(call(
                &paths,
                Call::RepoDrop {
                    id: args.pop(),
                    repo,
                    force,
                },
            )?)
        }
        Cmd::Agent {
            id,
            agent,
            model,
            account,
            task,
        } => match call(
            &paths,
            Call::Agent {
                id,
                agent,
                model,
                account,
                task,
            },
        )? {
            Reply::Started { address, warnings } => {
                warn(&warnings);
                println!("{address}");
                Ok(0)
            }
            r => unexpected(r),
        },
        Cmd::Status { id, json } => {
            let one = id.is_some();
            let Reply::Status {
                groups,
                sites,
                default_site,
                warnings,
            } = call(&paths, Call::Status { id })?
            else {
                return Err(Error::Fail("unexpected reply from the daemon".into()));
            };
            warn(&warnings);
            let stew = groups.first().and_then(|g| g.stews.first()).filter(|_| one);
            if json {
                let v = match stew {
                    Some(s) => serde_json::json!(s),
                    None => serde_json::json!({
                        "groups": groups,
                        "sites": sites,
                        "default_site": default_site,
                    }),
                };
                println!("{}", serde_json::to_string_pretty(&v).expect("serializes"));
            } else if let Some(s) = stew {
                print!("{}", show::full(s));
            } else {
                print!("{}", show::board(&groups));
            }
            Ok(0)
        }
        Cmd::Repo { cmd: RepoCmd::Ls } => {
            let Reply::Repos { repos, warnings } = call(&paths, Call::RepoLs)? else {
                return Err(Error::Fail("unexpected reply from the daemon".into()));
            };
            warn(&warnings);
            let width = repos.iter().map(|r| r.name.len()).max().unwrap_or(0);
            for r in repos {
                println!("{:<width$}  {}", r.name, r.remote);
            }
            Ok(0)
        }
        Cmd::Enter { id } => launch(
            &paths,
            Call::Where {
                id,
                argv: vec![],
                no_start: false,
                tty: true,
            },
        ),
        Cmd::Exec {
            id,
            no_start,
            tty,
            cmd,
        } => launch(
            &paths,
            Call::Where {
                id,
                argv: cmd,
                no_start,
                tty,
            },
        ),
        Cmd::Export { push } => match call(&paths, Call::Export { push })? {
            Reply::Exported { lines, warnings } => {
                warn(&warnings);
                for l in lines {
                    println!("{l}");
                }
                Ok(0)
            }
            r => unexpected(r),
        },
    }
}

fn warn(warnings: &[String]) {
    for w in warnings {
        eprintln!("stew: warning: {}", printable(w));
    }
}

fn unexpected(r: Reply) -> Result<u8> {
    Err(Error::Fail(format!(
        "unexpected reply from the daemon: {r:?}"
    )))
}

fn done(reply: Reply) -> Result<u8> {
    match reply {
        Reply::Done { warnings } => {
            warn(&warnings);
            Ok(0)
        }
        r => unexpected(r),
    }
}

/// `push` and `pull`: a line per repo; refused (2) when one was rejected or failed.
fn synced(reply: Reply) -> Result<u8> {
    match reply {
        Reply::Synced {
            lines,
            failed,
            warnings,
        } => {
            warn(&warnings);
            for l in lines {
                println!("{}", printable(&l));
            }
            Ok(if failed { 2 } else { 0 })
        }
        r => unexpected(r),
    }
}

/// Asks the daemon where the command runs, then runs it as this process (its exit code
/// and signals are the command's).
fn launch(paths: &Paths, call_: Call) -> Result<u8> {
    let Reply::Launch { argv, cwd, env } = call(paths, call_)? else {
        return Err(Error::Fail("unexpected reply from the daemon".into()));
    };
    let (prog, args) = argv
        .split_first()
        .ok_or_else(|| Error::Fail("the daemon gave an empty command".into()))?;
    let mut cmd = Command::new(prog);
    cmd.args(args).envs(env);
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    use std::os::unix::process::CommandExt;
    let e = cmd.exec();
    Err(Error::Fail(format!("cannot run {prog}: {e}")))
}

/// A brief from a file, or stdin for `-`.
fn read_brief(file: &str) -> Result<String> {
    use std::io::Read;
    let limit = stew::proto::MAX_BRIEF as u64 + 1;
    let mut text = String::new();
    let res = if file == "-" {
        std::io::stdin().take(limit).read_to_string(&mut text)
    } else {
        std::fs::File::open(file).and_then(|f| f.take(limit).read_to_string(&mut text))
    };
    res.map_err(|e| Error::Fail(format!("cannot read the brief {file}: {e}")))?;
    if text.len() > stew::proto::MAX_BRIEF {
        return Err(Error::Fail(format!(
            "the brief is longer than {} bytes",
            stew::proto::MAX_BRIEF
        )));
    }
    Ok(text)
}

/// The stew the CLI runs in: the nearest `notes/` clone walking up, by its branch
/// (`stew/<id>`).
fn own_stew() -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let root = cwd
        .ancestors()
        .find(|d| d.join("notes/.git").exists())?
        .to_path_buf();
    let out = Command::new("git")
        .arg("-C")
        .arg(root.join("notes"))
        .args(["symbolic-ref", "-q", "--short", "HEAD"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let id = branch.strip_prefix("stew/")?;
    stew::id::check(id).ok().map(|_| id.to_string())
}

/// The hub's socket: `STEW_HUB`, its path (in a stew: the box channel, or the host hub's),
/// else the hub on this host.
fn socket(paths: &Paths) -> Result<PathBuf> {
    match std::env::var("STEW_HUB") {
        Ok(hub) if !hub.is_empty() => Ok(hub.into()),
        _ => Ok(paths.socket()),
    }
}

/// One request to the daemon; its error replies become errors.
fn call(paths: &Paths, call: Call) -> Result<Reply> {
    let socket = socket(paths)?;
    let req = Request {
        stew: own_stew(),
        progress: std::io::stderr().is_terminal(),
        ..Request::new(call)
    };
    let reply = stew::proto::call_with(&socket, &req, |l| eprintln!("stew: {}", printable(l)))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::InvalidInput => Error::Fail(e.to_string()),
            _ => Error::Fail(format!(
                "cannot reach the stew daemon at {}: {e}",
                Path::new(&socket).display()
            )),
        })?;
    match reply {
        Reply::Error { kind, message } => Err(Error::from_reply(kind, message)),
        r => Ok(r),
    }
}
