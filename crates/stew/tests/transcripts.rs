//! Sessions export, one pass per site: fixture claude sessions under the test's HOME, a
//! stand-in `opencode` (never a real agent or real sessions), a bare transcripts remote;
//! through `stew export` and `stew down`.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{World, script};
use serde_json::Value;

/// `opencode` as the export uses it, its fixtures in `<its dir>/../oc`: `--version`;
/// `session list --format json`, listing a session of another dir always and those in
/// `sessions` (`<dir>\t<id>\t<updated>`) whose dir is under the cwd (one project for all,
/// as a dir without a repo is); `session export <id>` printing `<id>.json`. Every call is
/// logged; without `--standalone` it fails; with `fail` present it fails.
const OPENCODE: &str = r#"#!/bin/sh
fix=$(dirname "$0")/../oc
d=$(pwd -P)
printf '%s\t%s\n' "$d" "$*" >>"$fix/calls"
if [ "$1" = --version ]; then echo "opencode v9.9.9"; exit 0; fi
case " $* " in *" --standalone "*) ;; *) echo "not standalone" >&2; exit 9 ;; esac
if [ -e "$fix/fail" ]; then echo "it broke" >&2; exit 3; fi
if [ -e "$fix/fail-in" ] && [ "$d" = "$(cat "$fix/fail-in")" ]; then echo "it broke here" >&2; exit 3; fi
case "$1 $2" in
"session list")
	printf '[{"id":"ses_foreign","title":"x","updated":1,"created":1,"projectId":"g","directory":"/elsewhere"}'
	tab=$(printf '\t')
	while IFS=$tab read -r dir id up; do
		printf ',{"id":"%s","title":"t","updated":%s,"created":1000,"projectId":"p","directory":"%s"}' "$id" "$up" "$dir"
	done <"$fix/sessions"
	printf ']\n'
	;;
"session export") cat "$fix/$3.json" ;;
*) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#;

struct T {
    w: World,
    fix: PathBuf,
}

/// A dir as claude names its project dirs.
fn enc(dir: &Path) -> String {
    dir.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn setup() -> T {
    setup_with("")
}

fn setup_with(extra: &str) -> T {
    let mut w = World::new(extra);
    let bin = w.env.base.join("bin");
    let fix = w.env.base.join("oc");
    fs::create_dir_all(&fix).unwrap();
    fs::write(fix.join("sessions"), "").unwrap();
    script(&bin.join("opencode"), OPENCODE);
    w.path.push(bin);
    w.start();
    T { w, fix }
}

impl T {
    /// A file on the transcripts remote's main, if there.
    fn pushed(&self, file: &str) -> Option<String> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.w.transcripts)
            .args(["show", &format!("main:{file}")]);
        self.w.env.envs(&mut cmd);
        let out = cmd.output().unwrap();
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.fix.join("calls")).unwrap_or_default()
    }

    fn exports(&self) -> usize {
        self.calls().matches("session export").count()
    }

    /// A claude session jsonl under `~/.claude/projects/<cwd encoded>/`.
    fn claude(&self, session: &str, cwd: &Path, lines: &[&str]) -> PathBuf {
        self.claude_in(&self.w.env.home.join(".claude"), session, cwd, lines)
    }

    /// A claude session jsonl in claude config dir `config`.
    fn claude_in(&self, config: &Path, session: &str, cwd: &Path, lines: &[&str]) -> PathBuf {
        let d = config.join("projects").join(enc(cwd));
        fs::create_dir_all(&d).unwrap();
        let f = d.join(format!("{session}.jsonl"));
        let mut text = String::from("{\"type\":\"summary\",\"summary\":\"s\"}\n");
        for (i, l) in lines.iter().enumerate() {
            text.push_str(&format!(
                "{{\"cwd\":\"{}\",\"sessionId\":\"{session}\",\"version\":\"2.1.{i}\",\"timestamp\":\"2026-11-15T10:00:0{i}.000Z\",\"message\":\"{l}\"}}\n",
                cwd.display()
            ));
        }
        fs::write(&f, text).unwrap();
        f
    }

    /// A sub-agent of claude session `session` (made by `claude`), with claude's own meta
    /// beside it, and a tool output that is never exported.
    fn subagent(&self, session: &Path, agent: &str, cwd: &Path) {
        let dir = session.with_extension("").join("subagents");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(format!("{agent}.jsonl")),
            format!(
                "{{\"cwd\":\"{}\",\"timestamp\":\"2026-11-15T11:00:00.000Z\",\"message\":\"sub\",\"toolUseResult\":\"twice\"}}\n{{\"type\":\"api-request-blob\"}}\n",
                cwd.display()
            ),
        )
        .unwrap();
        fs::write(
            dir.join(format!("{agent}.meta.json")),
            "{\"agentType\":\"x\"}\n",
        )
        .unwrap();
        let tools = session.with_extension("").join("tool-results");
        fs::create_dir_all(&tools).unwrap();
        fs::write(tools.join("out.txt"), "tool output").unwrap();
    }

    fn oc_session(&self, dir: &Path, id: &str, updated: u64, body: &str) {
        let list = fs::read_to_string(self.fix.join("sessions")).unwrap();
        let mut lines: Vec<String> = list
            .lines()
            .filter(|l| !l.contains(&format!("\t{id}\t")))
            .map(String::from)
            .collect();
        lines.push(format!("{}\t{id}\t{updated}", dir.display()));
        fs::write(self.fix.join("sessions"), lines.join("\n") + "\n").unwrap();
        fs::write(
            self.fix.join(format!("{id}.json")),
            format!("{{\"info\":{{\"id\":\"{id}\"}},\"messages\":[\"{body}\"]}}\n"),
        )
        .unwrap();
    }
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn sessions_are_filed_by_the_stew_they_ran_in() {
    let t = setup();
    let w = &t.w;
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    let r = root.to_str().unwrap();

    // in the root and in a clone: its own; in the site's dir itself: unassigned; another
    // stew's root whose encoding looks like a subdir: that one's; elsewhere on the host:
    // not the site's
    let s1 = t.claude("s1", &root, &["hi", "there"]);
    t.claude("s2", &root.join("a"), &["in a"]);
    let lookalike = w.stews.join(format!("{id}-x"));
    t.claude("s3", &lookalike, &["other"]);
    t.claude("s4", Path::new("/elsewhere"), &["far"]);
    t.claude("s5", &w.stews, &["between"]);
    t.subagent(&s1, "agent-a1", &root);
    // a deep dir: claude's project dir name is longer than any session id
    let deep = root.join("d".repeat(140));
    t.claude("deep", &deep, &["deep"]);
    // links below projects/ are never followed: a session dir, a subagents dir
    let elsewhere = w.env.base.join("elsewhere-sessions");
    fs::create_dir_all(elsewhere.join("ses/subagents")).unwrap();
    let followed = format!("{{\"cwd\":\"{}\"}}\n", root.display());
    fs::write(elsewhere.join("ses/subagents/agent-l.jsonl"), &followed).unwrap();
    let project = s1.parent().unwrap();
    std::os::unix::fs::symlink(elsewhere.join("ses"), project.join("s9")).unwrap();
    fs::write(project.join("s9.jsonl"), &followed).unwrap();
    fs::create_dir_all(project.join("s8")).unwrap();
    std::os::unix::fs::symlink(
        elsewhere.join("ses/subagents"),
        project.join("s8/subagents"),
    )
    .unwrap();
    t.oc_session(&root, "ses_root", 5000, "root one");
    t.oc_session(&root.join("a"), "ses_a", 6000, "a one");

    let out = w.ok(&["export"]);
    assert!(
        out.stdout.contains("t: 9 session(s), 19 file(s) written"),
        "{}{}",
        out.stdout,
        out.stderr
    );
    assert!(
        out.stdout.contains("t2: not running, skipped"),
        "{}",
        out.stdout
    );
    // no `host_sessions:`: no host pass
    assert!(!out.stdout.contains("host "), "{}", out.stdout);
    // the first export commits (nothing was committed before) and pushes
    assert_eq!(
        t.pushed(&format!("{id}/claude-s1.jsonl")).as_deref(),
        Some(fs::read_to_string(&s1).unwrap().as_str())
    );
    let meta = json(&t.pushed(&format!("{id}/claude-s1.meta.json")).unwrap());
    assert_eq!(meta["agent"], "claude");
    assert_eq!(meta["version"], "2.1.1");
    assert_eq!(meta["stew"], id.as_str());
    assert_eq!(meta["session"], "s1");
    assert_eq!(meta["dir"], ".");
    assert_eq!(meta["created"], "2026-11-15T10:00:00.000Z");
    assert_eq!(meta["updated"], "2026-11-15T10:00:01.000Z");
    assert_eq!(
        json(&t.pushed(&format!("{id}/claude-s2.meta.json")).unwrap())["dir"],
        "a"
    );
    assert!(t.pushed(&format!("{id}-x/claude-s3.jsonl")).is_some());
    // unassigned: under the site's name and its project dir
    let project = enc(&w.stews);
    let meta = json(
        &t.pushed(&format!("unassigned/n/t/{project}/claude-s5.meta.json"))
            .unwrap(),
    );
    // unassigned: where it ran, as it is
    assert_eq!(meta["stew"], "unassigned");
    assert_eq!(meta["dir"], w.stews.to_str().unwrap());
    let meta = json(&t.pushed(&format!("{id}/opencode-ses_a.meta.json")).unwrap());
    assert_eq!(meta["agent"], "opencode");
    assert_eq!(meta["version"], "opencode v9.9.9");
    assert_eq!(meta["dir"], "a");
    assert_eq!(meta["created"], "1970-01-01T00:00:01.000Z");
    assert_eq!(meta["updated"], "1970-01-01T00:00:06.000Z");
    assert!(
        t.pushed(&format!("{id}/opencode-ses_root.json"))
            .unwrap()
            .contains("root one")
    );
    // a sub-agent: with its session, claude's own meta beside ours; no tool outputs
    let sub = format!("{id}/claude-s1/subagents/agent-a1");
    // stored stripped; its sha256 is the source's
    let stored = t.pushed(&format!("{sub}.jsonl")).unwrap();
    assert!(stored.contains("sub"), "{stored}");
    assert!(
        !stored.contains("twice") && !stored.contains("api-request-blob"),
        "{stored}"
    );
    let source = s1.with_extension("").join("subagents/agent-a1.jsonl");
    let sum = Command::new("sha256sum").arg(&source).output().unwrap();
    let sum = String::from_utf8(sum.stdout).unwrap();
    assert_eq!(
        t.pushed(&format!("{sub}.claude-meta.json")).unwrap(),
        "{\"agentType\":\"x\"}\n"
    );
    let meta = json(&t.pushed(&format!("{sub}.meta.json")).unwrap());
    assert_eq!(meta["sha256"], sum.split(' ').next().unwrap());
    assert_eq!(
        (&meta["session"], &meta["subagent"]),
        (&Value::from("s1"), &Value::from("agent-a1"))
    );
    assert!(
        t.pushed(&format!("{id}/claude-deep.jsonl"))
            .unwrap()
            .contains("deep")
    );
    let tree = w.git(&w.transcripts, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(!tree.contains("agent-l"), "{tree}");
    assert!(
        !tree.contains("tool-results") && !tree.contains("out.txt"),
        "{tree}"
    );
    assert!(
        !tree.contains("s4") && !tree.contains("ses_foreign"),
        "{tree}"
    );
    // nothing absolute of the host in a stew's metadata
    assert!(
        !t.pushed(&format!("{id}/claude-s1.meta.json"))
            .unwrap()
            .contains(r)
    );
    // one pass: lists in the site's dir, each stew's root and one clone per repo (notes
    // and a), exports in the dir its list ran in, all standalone
    let calls = t.calls();
    let base = w.stews.display();
    for want in [
        format!("{base}\tsession list --format json"),
        format!("{r}\tsession list"),
        format!("{r}/a\tsession list"),
        format!("{r}/notes\tsession list"),
    ] {
        assert!(calls.contains(&want), "{want}: {calls}");
    }
    assert!(
        calls.contains("\tsession export ses_a --standalone"),
        "{calls}"
    );

    // unchanged: nothing sent again, nothing written
    let before = t.exports();
    let out = w.ok(&["export"]);
    assert!(
        out.stdout.contains("9 session(s), 0 file(s) written"),
        "{}",
        out.stdout
    );
    assert_eq!(t.exports(), before);

    // changed: written, but a timer run commits only daily; --push at once
    t.claude("s1", &root, &["hi", "there", "more"]);
    t.oc_session(&root.join("a"), "ses_a", 7000, "a two");
    let out = w.ok(&["export"]);
    assert!(
        out.stdout.contains("9 session(s), 4 file(s) written"),
        "{}",
        out.stdout
    );
    assert_eq!(t.exports(), before + 1);
    assert!(
        !t.pushed(&format!("{id}/claude-s1.jsonl"))
            .unwrap()
            .contains("more")
    );
    w.ok(&["export", "--push"]);
    // only what was appended was sent, and appended
    assert_eq!(
        t.pushed(&format!("{id}/claude-s1.jsonl")).as_deref(),
        Some(fs::read_to_string(&s1).unwrap().as_str())
    );
    let meta = json(&t.pushed(&format!("{id}/claude-s1.meta.json")).unwrap());
    assert_eq!(meta["size"], fs::metadata(&s1).unwrap().len());
    assert_eq!(meta["stored_size"], meta["size"]);
    assert_eq!(meta["created"], "2026-11-15T10:00:00.000Z");
    assert_eq!(meta["updated"], "2026-11-15T10:00:02.000Z");
    assert!(
        t.pushed(&format!("{id}/opencode-ses_a.json"))
            .unwrap()
            .contains("a two")
    );

    // down: a failing export refuses (nothing taken down); fixed, it exports and pushes
    w.sh(&root, "git -C notes push -q");
    t.claude("s1", &root, &["six"]);
    t.oc_session(&root, "ses_root", 9000, "root two");
    fs::write(t.fix.join("fail"), "").unwrap();
    let res = w.stew(&["down", &id]);
    assert_eq!(res.code, 2, "{}", res.stderr);
    assert!(
        res.stderr.contains("exporting the sessions failed"),
        "{}",
        res.stderr
    );
    assert!(root.is_dir());
    fs::remove_file(t.fix.join("fail")).unwrap();
    let res = w.ok(&["down", &id]);
    assert!(!root.exists(), "{}", res.stderr);
    // rewritten shorter: sent whole, not appended
    assert_eq!(
        t.pushed(&format!("{id}/claude-s1.jsonl")).as_deref(),
        Some(fs::read_to_string(&s1).unwrap().as_str())
    );
    assert!(
        t.pushed(&format!("{id}/opencode-ses_root.json"))
            .unwrap()
            .contains("root two")
    );
}

/// A growing claude session is appended to: a line still being written waits for the next
/// export, and what an append cut short left in the checkout is dropped first.
#[test]
fn claude_sessions_are_appended_line_by_line() {
    let t = setup();
    let w = &t.w;
    let id = w.new_stew(&[]);
    let root = w.root(&id);
    let s1 = t.claude("s1", &root, &["hi"]);
    let whole = fs::read_to_string(&s1).unwrap();
    let mut f = fs::OpenOptions::new().append(true).open(&s1).unwrap();
    std::io::Write::write_all(&mut f, b"{\"half").unwrap();
    w.ok(&["export", "--push"]);
    let file = format!("{id}/claude-s1.jsonl");
    assert_eq!(t.pushed(&file).as_deref(), Some(whole.as_str()));
    let meta = json(&t.pushed(&format!("{id}/claude-s1.meta.json")).unwrap());
    assert_eq!(meta["size"], whole.len());
    assert_eq!(meta["stored_size"], whole.len());
    assert!(meta.get("sha256").is_none(), "{meta}");

    // the line done, and an image pasted in a user's message and one in a tool result
    let user = r#"{"type":"user","message":{"role":"user","content":[{"type":"image","source":{"type":"base64","data":"cGFzdGVk"}},{"type":"tool_result","content":[{"type":"image","source":{"type":"base64","data":"cmVhZA=="}}]}]},"timestamp":"2026-11-15T10:00:09.000Z"}"#;
    std::io::Write::write_all(&mut f, format!("\":1}}\n{user}\n").as_bytes()).unwrap();
    // an append cut short in the checkout: dropped
    let stored = w.env.home.join(".local/share/stew/transcripts").join(&file);
    let mut g = fs::OpenOptions::new().append(true).open(&stored).unwrap();
    std::io::Write::write_all(&mut g, b"garbage").unwrap();
    w.ok(&["export", "--push"]);
    let want = format!(
        "{whole}{{\"half\":1}}\n{}\n",
        user.replace("cmVhZA==", "<8 bytes dropped>")
    );
    assert_eq!(t.pushed(&file).as_deref(), Some(want.as_str()));
    let meta = json(&t.pushed(&format!("{id}/claude-s1.meta.json")).unwrap());
    assert_eq!(meta["size"], fs::metadata(&s1).unwrap().len());
    assert_eq!(meta["stored_size"], want.len());
    assert_eq!(meta["created"], "2026-11-15T10:00:00.000Z");
    assert_eq!(meta["updated"], "2026-11-15T10:00:09.000Z");
    assert!(meta["sha256"].is_string(), "{meta}");

    // unchanged: nothing written
    let out = w.ok(&["export"]);
    assert!(out.stdout.contains("0 file(s) written"), "{}", out.stdout);
}

#[test]
fn incomplete_exports_and_no_transcripts_repo() {
    let t = setup();
    let w = &t.w;
    let id = w.new_stew(&[]);
    let root = w.root(&id);
    t.oc_session(&root, "ses_x", 1, "x");

    // --force goes down without its sessions, and says so
    fs::write(t.fix.join("fail"), "").unwrap();
    let res = w.ok(&["down", "--force", &id]);
    assert!(
        res.stderr.contains("sessions not exported (--force)"),
        "{}",
        res.stderr
    );
    assert!(!root.exists());
    fs::remove_file(t.fix.join("fail")).unwrap();

    // a bad listing is incomplete, never silently empty
    w.ok(&["up", &id]);
    script(
        &w.env.base.join("bin/opencode"),
        "#!/bin/sh\n[ \"$1\" = --version ] && echo v1 && exit 0\necho 'No sessions, but not JSON'\n",
    );
    let out = w.ok(&["export"]);
    assert!(out.stdout.contains("(incomplete)"), "{}", out.stdout);
    assert!(out.stderr.contains("not a JSON list"), "{}", out.stderr);
    let res = w.stew(&["down", &id]);
    assert_eq!(res.code, 2, "{}", res.stderr);
    assert!(root.is_dir());

    // a session gone between the list and the send: said not sent, once
    let gone = t.claude("s9", &root, &["x"]);
    let mut cmd = Command::new("sh");
    cmd.args(["-c", stew::transcripts::EXPORT, "stew", "send"])
        .current_dir(&w.stews)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    w.env.envs(&mut cmd);
    cmd.env("PATH", w.path_var());
    fs::remove_file(&gone).unwrap();
    let mut child = cmd.spawn().unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("C\t{}\n", gone.display()).as_bytes())
        .unwrap();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    assert!(
        out.starts_with(&format!("N\t{}\tcannot read it", gone.display())),
        "{out}"
    );
    assert!(out.ends_with("DONE\n"), "{out}");

    // without `transcripts:`: export refuses, down warns and goes on
    let config = w.env.home.join(".config/stew/config.yaml");
    let text: String = fs::read_to_string(&config)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("transcripts:"))
        .map(|l| format!("{l}\n"))
        .collect();
    fs::write(&config, text).unwrap();
    let res = w.stew(&["export"]);
    assert_eq!(res.code, 1);
    assert!(res.stderr.contains("no transcripts repo"), "{}", res.stderr);
    let res = w.ok(&["down", &id]);
    assert!(
        res.stderr.contains("sessions are not exported"),
        "{}",
        res.stderr
    );
    assert!(!root.exists());
}

/// In a box (scope `all`) every claude session in HOME is listed, wherever it ran.
#[test]
fn a_box_lists_every_session() {
    let t = setup();
    let w = &t.w;
    t.claude("far", Path::new("/elsewhere"), &["x"]);
    t.claude("near", &w.stews.join("brisk-otter"), &["y"]);
    fs::create_dir_all(&w.stews).unwrap();
    let list = |scope: &str| {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", stew::transcripts::EXPORT, "stew", "list", scope])
            .current_dir(&w.stews);
        w.env.envs(&mut cmd);
        // the stand-in opencode, never one of the host's
        cmd.env("PATH", w.path_var());
        String::from_utf8(cmd.output().unwrap().stdout).unwrap()
    };
    let all = list("all");
    assert!(
        all.contains("far.jsonl") && all.contains("near.jsonl"),
        "{all}"
    );
    let base = list("base");
    assert!(
        !base.contains("far.jsonl") && base.contains("near.jsonl"),
        "{base}"
    );
}

/// `down` refuses over its own sessions only: what the export misses of another stew is a
/// warning.
#[test]
fn down_waits_only_for_its_own_sessions() {
    let t = setup();
    let w = &t.w;
    // both with a clone of one repo: each stew's sessions are listed from its own clone
    let a = w.env.remote("a", &["main"], "main");
    let mine = w.new_stew(&[a.to_str().unwrap()]);
    let other = w.new_stew(&[a.to_str().unwrap()]);
    w.ok(&["export"]);
    let calls = t.calls();
    for id in [&mine, &other] {
        let want = format!("{}/a\tsession list", w.root(id).display());
        assert!(calls.contains(&want), "{want}: {calls}");
    }
    // listing fails in the other stew's clone only
    fs::write(
        t.fix.join("fail-in"),
        w.root(&other).join("a").to_str().unwrap(),
    )
    .unwrap();
    let r = w.ok(&["down", &mine]);
    assert!(!w.root(&mine).exists());
    assert!(
        r.stderr
            .contains("sessions not exported: opencode session list in"),
        "{}",
        r.stderr
    );
    let r = w.stew(&["down", &other]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.contains("exporting the sessions failed"),
        "{}",
        r.stderr
    );
    assert!(w.root(&other).exists());
}

/// A worker started in claude's scratchpad of a session in a stew (outside its root) is
/// that stew's; one whose project dir names a stew but that can't be filed under it
/// refuses that stew's `down`, and the root is kept.
#[test]
fn scratchpad_sessions_and_missed_ones() {
    let t = setup();
    let w = &t.w;
    let id = w.new_stew(&[]);
    let root = w.root(&id);
    t.claude("c0ffee01", &root, &["parent"]);
    let tmp = w.env.base.join("tmp/claude-1");
    let pad = tmp.join(enc(&root)).join("c0ffee01/scratchpad/work");
    t.claude("w1", &pad, &["worker"]);
    w.ok(&["export"]);
    let meta = json(&t.pushed(&format!("{id}/claude-w1.meta.json")).unwrap());
    assert_eq!(meta["stew"], id.as_str());
    // its parent session gone: it can't be told where it ran, and down says so
    let orphan = tmp.join(enc(&root)).join("c0ffee02/scratchpad");
    t.claude("w2", &orphan, &["lost"]);
    let r = w.stew(&["down", &id]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.contains("w2.jsonl ran outside its stew"),
        "{}",
        r.stderr
    );
    assert!(root.exists());
}

/// `host_sessions:`: the host's own claude sessions, from scratch config dirs: one outside
/// every stew under `unassigned/<node>/<project>/`, one in a host stew's root under that
/// stew (once, however many dirs have it), a sub-agent with its session, a `projects` that
/// is a link to another config's read once, links below it never followed, nothing
/// written into them.
#[test]
fn the_host_pass() {
    let scratch = common::Env::new();
    let (c1, c2) = (scratch.base.join("cfg1"), scratch.base.join("cfg2"));
    // a host site whose dir is configured through a link, with a trailing slash
    let real = scratch.base.join("real-stews");
    fs::create_dir_all(&real).unwrap();
    let linked = scratch.base.join("linked-stews");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let t = setup_with(&format!(
        "  tl: {{driver: host, root: {}/}}\nhost_sessions:\n  claude: [{}, {}, ~/.claude, {}/none]\n",
        linked.display(),
        c1.display(),
        c2.display(),
        scratch.base.display()
    ));
    let w = &t.w;
    let id = w.new_stew(&[]);
    let root = w.root(&id);
    let talk = PathBuf::from("/elsewhere/talk");
    let x = t.claude_in(&c1, "x", &talk, &["design"]);
    t.subagent(&x, "agent-q", &talk);
    t.claude_in(&c1, "y", &root, &["in the stew"]);
    let there = w.new_stew(&["--site", "tl"]);
    t.claude_in(&c1, "w", &real.join(&there), &["linked"]);
    // the same session where the host site's own pass finds it too
    t.claude("y", &root, &["in the stew"]);
    fs::create_dir_all(&c2).unwrap();
    std::os::unix::fs::symlink(c1.join("projects"), c2.join("projects")).unwrap();
    // a link below `projects`: never followed
    let other = scratch.base.join("other");
    let far = Path::new("/elsewhere/z");
    t.claude_in(&other, "z", far, &["no"]);
    std::os::unix::fs::symlink(
        other.join("projects").join(enc(far)),
        c1.join("projects/linked"),
    )
    .unwrap();
    let listing = |d: &Path| {
        let out = Command::new("find").arg(d).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let before = listing(&c1);

    let out = w.ok(&["export", "--push"]);
    // the node's name (the world's `node: n`)
    let machine = "n";
    // cfg1 (x, its sub-agent, y) and ~/.claude (y): cfg2's history is cfg1's
    assert!(
        out.stdout
            .contains(&format!("host {machine}: 5 session(s)")),
        "{}{}",
        out.stdout,
        out.stderr
    );
    let folder = format!("unassigned/{machine}/{}", enc(&talk));
    assert!(
        t.pushed(&format!("{folder}/claude-x.jsonl"))
            .unwrap()
            .contains("design")
    );
    assert!(
        t.pushed(&format!("{folder}/claude-x/subagents/agent-q.jsonl"))
            .is_some()
    );
    assert!(
        t.pushed(&format!("{id}/claude-y.jsonl"))
            .unwrap()
            .contains("in the stew")
    );
    let tree = w.git(&w.transcripts, &["ls-tree", "-r", "--name-only", "main"]);
    assert_eq!(tree.matches("claude-y.jsonl").count(), 1, "{tree}");
    // through the link: under its stew, once
    assert!(t.pushed(&format!("{there}/claude-w.jsonl")).is_some());
    assert_eq!(tree.matches("claude-w.jsonl").count(), 1, "{tree}");
    assert!(
        !tree.contains("claude-z") && !tree.contains("tool-results"),
        "{tree}"
    );
    assert_eq!(
        listing(&c1),
        before,
        "the host pass wrote into a config dir"
    );

    // unchanged: nothing written again
    let out = w.ok(&["export"]);
    assert!(
        out.stdout
            .contains(&format!("host {machine}: 5 session(s), 0 file(s) written")),
        "{}",
        out.stdout
    );
}
