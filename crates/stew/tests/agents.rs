//! Agents on the host driver with a real hc: the hub's core (hc's default session, in the
//! test's own runtime and state dirs) gets a placed stew as a machine, `stew agent` and
//! `new --start` start a tab of the stew's space, status shows them, `down` takes the
//! machine and the stew's own core away. The agents are stand-ins (`claude` scripts that
//! log what they got and report `working` over OSC 7501), never real agents.
//!
//! Everything started here is stopped by PID or through hc's own `server stop` per
//! session.

mod common;

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use common::{Kid, World, script, wait_for};
use serde_json::Value;

const STANDIN: &str = r#"#!/bin/sh
log="$STANDIN_LOG/$(basename "$PWD")-$(basename "$0")-$$"
{
  printf 'argv'; for a in "$@"; do printf '\t%s' "$a"; done; printf '\n'
  echo "hub $STEW_HUB"
  echo "session $HC_SESSION"
} > "$log.tmp" && mv "$log.tmp" "$log"
printf '\033]7501;state=working:app=standin\033\\'
exec sleep 600
"#;

struct T {
    w: World,
    log: PathBuf,
    core: Option<Kid>,
}

impl Drop for T {
    fn drop(&mut self) {
        // the daemon first: nothing redials a stew's core through it after this. An hc call
        // it had in flight can still start a core, so every session is stopped until two
        // rounds a while apart find none running.
        self.w.daemon.take();
        self.core.take();
        let state = self.w.env.home.join(".local/state/herdr-core");
        let mut quiet = 0;
        for _ in 0..10 {
            let mut stopped = false;
            if let Ok(dirs) = fs::read_dir(&state) {
                for d in dirs.flatten() {
                    let s = d.file_name().to_string_lossy().into_owned();
                    stopped |= self.hc_in(&s, &["server", "stop", "--json"])["stopped"] == true;
                }
            }
            quiet = if stopped { 0 } else { quiet + 1 };
            if quiet == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1200));
        }
    }
}

impl T {
    fn hc_in(&self, session: &str, args: &[&str]) -> Value {
        let mut cmd = Command::new("hc");
        cmd.args(args).stdin(Stdio::null());
        self.w.env.envs(&mut cmd);
        cmd.env("HC_SESSION", session);
        let out = cmd.output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    }

    fn machines(&self) -> Vec<String> {
        self.hc_in("default", &["machine", "ls", "--json"])["machines"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| m["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The terminals of stew `id`'s herdr space, by name, with their tab label.
    fn space(&self, id: &str) -> Vec<(String, String)> {
        let v = self.hc_in("default", &["ls", "--label", "herdr.space=stew", "--json"]);
        let mut out: Vec<(String, String)> = v["terminals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| {
                t["address"]
                    .as_str()
                    .is_some_and(|a| a.starts_with(&format!("{id}/")))
            })
            .map(|t| {
                let name = t["name"].as_str().unwrap_or("").to_string();
                let g = self.hc_in("default", &["get", &format!("{id}/{name}"), "--json"]);
                (
                    name,
                    g["labels"]["herdr.tab"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        out.sort();
        out
    }

    /// What a stand-in logged in stew `id` (waits for it).
    fn standin(&self, id: &str) -> String {
        let prefix = format!("{id}-claude-");
        let mut found = None;
        wait_for(&format!("claude in {id}"), 20, || {
            found = fs::read_dir(&self.log).unwrap().flatten().find(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with(&prefix) && !n.ends_with(".tmp")
            });
            found.is_some()
        });
        fs::read_to_string(found.unwrap().path()).unwrap()
    }
}

fn setup() -> T {
    let mut w = World::new("");
    let bin = w.env.base.join("bin");
    script(&bin.join("claude"), STANDIN);
    let log = w.env.base.join("log");
    fs::create_dir_all(&log).unwrap();
    // the hub's core, as stew-hc.service runs it: hc's default session, `stew` and the
    // agents by name on PATH
    w.path.push(bin);
    let mut cmd = Command::new("hc");
    cmd.arg("serve")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    w.env.envs(&mut cmd);
    cmd.env("STEW_HUB", &w.socket)
        .env("STANDIN_LOG", &log)
        .env("PATH", w.path_var());
    let core = Kid(cmd.spawn().unwrap());
    let socket = w.env.runtime().join("herdr-core/default.sock");
    wait_for("the hub's hc core", 15, || {
        UnixStream::connect(&socket).is_ok()
    });
    w.start();
    T {
        w,
        log,
        core: Some(core),
    }
}

#[test]
fn agents_in_placed_stews() {
    let t = setup();
    let w = &t.w;
    let brief = w.env.base.join("brief.md");
    fs::write(&brief, "Do it.\n").unwrap();
    let r = w.ok(&["new", "--brief", brief.to_str().unwrap(), "--start"]);
    let id = r.stdout.trim().to_string();
    assert!(
        r.stderr.contains(&format!("agent {id}/claude-1")),
        "{}",
        r.stderr
    );
    assert_eq!(
        t.machines(),
        std::slice::from_ref(&id),
        "connected when placed"
    );
    let got = t.standin(&id);
    assert!(
        got.starts_with("argv\tYour brief is in notes/BRIEF.md.\n"),
        "{got}"
    );
    assert!(got.contains(&format!("session stew-{id}\n")), "{got}");

    // another, by `stew agent`: a tab of the stew's space, next to its shell
    let r = w.ok(&["agent", &id, "the task"]);
    assert_eq!(r.stdout.trim(), format!("{id}/claude-2"));
    assert_eq!(
        t.space(&id),
        [
            ("claude-1".to_string(), "claude-1".to_string()),
            ("claude-2".into(), "claude-2".into()),
            ("stew-shell".into(), "shell".into())
        ]
    );
    let mut v = Value::Null;
    wait_for("the agents to report working", 20, || {
        v = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
        v["groups"][0]["stews"][0]["agents"]
            .as_array()
            .is_some_and(|a| a.len() == 2 && a.iter().all(|x| x["status"] == "working"))
    });
    assert_eq!(
        v["groups"][0]["stews"][0]["agents"][0]["address"],
        format!("{id}/claude-1")
    );
    let board = w.ok(&["status"]).stdout;
    assert!(
        board.contains("[claude-1 working]  [claude-2 working]"),
        "{board}"
    );

    // down: the machine goes, and the stew's own core with its agents
    w.sh(&w.root(&id), "git -C notes push -q");
    w.ok(&["down", &id]);
    assert!(t.machines().is_empty());
    assert_eq!(
        t.hc_in(&format!("stew-{id}"), &["server", "stop", "--json"])["stopped"],
        false
    );
    // up again: connected again, no agents
    w.ok(&["up", &id]);
    assert_eq!(t.machines(), std::slice::from_ref(&id));
    assert_eq!(
        t.space(&id),
        [("stew-shell".to_string(), "shell".to_string())]
    );
    w.ok(&["down", &id]);
}

#[test]
fn reconnect_after_the_core_forgot() {
    let t = setup();
    let w = &t.w;
    let id = w.new_stew(&[]);
    assert_eq!(t.machines(), std::slice::from_ref(&id));
    // what a core that lost its state has: no machine, no shell
    t.hc_in("default", &["machine", "rm", &id, "--json"]);
    t.hc_in(&format!("stew-{id}"), &["server", "stop", "--json"]);
    assert!(t.machines().is_empty());
    let v: Value = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
    assert_eq!(v["groups"][0]["stews"][0]["problem"], "not connected");
    let board = w.ok(&["status"]).stdout;
    assert!(
        board.contains(&format!("[n/t, not connected: stew up {id}]")),
        "{board}"
    );

    w.ok(&["reconnect"]);
    assert_eq!(t.machines(), std::slice::from_ref(&id));
    assert_eq!(
        t.space(&id),
        [("stew-shell".to_string(), "shell".to_string())]
    );
    let v: Value = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
    assert_eq!(v["groups"][0]["stews"][0]["problem"], Value::Null);
    assert_eq!(v["sites"], serde_json::json!(["t", "t2"]));
    assert_eq!(v["default_site"], "t");
    // again: nothing to do, nothing doubled
    w.ok(&["reconnect"]);
    assert_eq!(t.space(&id).len(), 1);
    w.ok(&["down", &id]);
}
