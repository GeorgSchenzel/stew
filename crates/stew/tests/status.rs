//! `status` and `repo ls` on scratch remotes: the board by state, placement, blocked, done
//! stews older than two weeks hidden, old branches without `state:` ignored, one stew in
//! full; one `bento cell ls` per site, against a stand-in bento.

mod common;

use std::fs;

use common::{World, script};
use serde_json::Value;

/// A branch pushed to the notes remote by hand, with `stew.yaml` and an optional LOG.md,
/// committed `days` ago.
fn branch(w: &World, id: &str, yaml: &str, log: Option<&str>, days: u32) {
    let dir = w.env.base.join(format!("hand/{id}"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("stew.yaml"), yaml).unwrap();
    if let Some(l) = log {
        fs::write(dir.join("LOG.md"), l).unwrap();
    }
    w.sh(
        &dir,
        &format!(
            "git init -q && git add . && d=\"$(date -u -d '{days} days ago' +%s) +0000\" && GIT_COMMITTER_DATE=$d GIT_AUTHOR_DATE=$d git commit -qm x && git push -q {} HEAD:refs/heads/stew/{id}",
            w.notes.display()
        ),
    );
}

fn json(w: &World, args: &[&str]) -> Value {
    serde_json::from_str(&w.ok(args).stdout).unwrap()
}

fn find<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    v["stews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
}

#[test]
fn the_board() {
    let mut w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let later = w.new_stew(&["--backlog", "--title", "Later"]);
    let id = w.new_stew(&[a.to_str().unwrap(), "--title", "Port forwarding"]);
    let root = w.root(&id);
    // the agent keeps its stew.yaml and its log
    w.sh(
        &root.join("notes"),
        &format!(
            "printf 'summary: Forward websockets.\\nneeds: [{later}]\\n' >> stew.yaml && echo '- 2026-11-28 ws works' >> LOG.md && git commit -qam work && git push -q"
        ),
    );
    branch(
        &w,
        "fresh-done",
        "state: done\ntitle: Fresh\n",
        Some("- a\n- closed\n"),
        3,
    );
    branch(&w, "old-done", "state: done\ntitle: Old\n", None, 20);
    branch(
        &w,
        "old-model-k3fq",
        "id: old-model-k3fq\ntitle: Old model\n",
        None,
        1,
    );
    branch(&w, "broken-yak", "state: [\n", None, 1);
    w.start();

    let r = w.ok(&["status"]);
    let board = r.stdout;
    let want_active = format!(
        "active\n  {id}  Port forwarding  [t up]  [blocked: {later}]\n    Forward websockets.\n    repos: a@main\n    - 2026-11-28 ws works\n"
    );
    assert!(board.starts_with(&want_active), "{board}");
    assert!(
        board.contains(&format!("backlog\n  {later}  Later\n")),
        "{board}"
    );
    assert!(
        board.contains("done\n  fresh-done  Fresh\n    - closed\n"),
        "{board}"
    );
    assert!(
        !board.contains("old-done") && !board.contains("old-model"),
        "{board}"
    );
    assert!(
        r.stderr.contains("stew/broken-yak: stew.yaml"),
        "{}",
        r.stderr
    );

    let v = json(&w, &["status", "--json"]);
    let s = find(&v, &id).unwrap();
    assert_eq!(s["state"], "active");
    assert_eq!(
        (&s["site"], &s["live"]),
        (&Value::from("t"), &Value::from("up"))
    );
    assert_eq!(s["blocked"], serde_json::json!([later]));
    assert_eq!(s["repos"][0]["branch"], "main");
    assert_eq!(find(&v, &later).unwrap()["site"], Value::Null);
    assert!(find(&v, "old-done").is_none() && find(&v, "broken-yak").is_none());

    // one stew in full, a hidden one too
    let full = w.ok(&["status", &id]).stdout;
    assert!(full.starts_with(&format!("{id}  Port forwarding\nstate    active\nplaced   t (up)\nblocked  {later}\nneeds    {later}\n")), "{full}");
    assert!(full.contains("\nlog\n  - "), "{full}");
    let old = json(&w, &["status", "old-done", "--json"]);
    assert_eq!(old["title"], "Old");
    assert_ne!(w.stew(&["status", "no-such"]).code, 0);

    // its need done (pushed by someone else): no longer blocked once fetched
    let other = w.env.base.join("other");
    w.git(
        &w.env.base,
        &[
            "clone",
            "-q",
            "-b",
            &format!("stew/{later}"),
            w.notes.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    w.sh(
        &other,
        "sed -i s/backlog/done/ stew.yaml && git commit -qam done && git push -q",
    );
    w.start();
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, &id).unwrap()["blocked"], serde_json::json!([]));
    assert_eq!(find(&v, &later).unwrap()["state"], "done");

    // a done stew that is still placed is listed, flagged for `down`
    w.sh(
        &root.join("notes"),
        "sed -i s/active/done/ stew.yaml && git commit -qam done && git push -q",
    );
    w.start();
    let board = w.ok(&["status"]).stdout;
    assert!(
        board.contains(&format!("[t up, done: stew down {id}]")),
        "{board}"
    );

    let repos = w.ok(&["repo", "ls"]).stdout;
    assert_eq!(repos, format!("a  {}\n", a.display()));
}

/// Placed stews of a bento site: their state comes from one `cell ls` for the whole site.
#[test]
fn one_cell_ls_per_site() {
    let mut w = World::new("  b: {driver: bento, box: dev}\n");
    let bin = w.env.base.join("bin");
    let log = w.env.base.join("bento.log");
    script(
        &bin.join("bento"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\ncase \"$1 $2\" in\n'cell ls') echo '[{{\"name\": \"up-one\", \"dir\": \"/workspace/up-one\", \"state\": \"up\"}}]' ;;\nesac\n",
            log.display()
        ),
    );
    w.path.push(bin);
    branch(&w, "up-one", "state: active\n", None, 0);
    branch(&w, "gone-two", "state: backlog\n", None, 0);
    w.env.write(
        ".local/state/stew/state.json",
        "{\"stews\": {\"up-one\": {\"site\": \"b\"}, \"gone-two\": {\"site\": \"b\"}}}",
    );
    w.start();
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, "up-one").unwrap()["live"], "up");
    // the box runs and lists other cells: this one is missing
    assert_eq!(find(&v, "gone-two").unwrap()["live"], "missing");
    let calls = fs::read_to_string(&log).unwrap();
    assert_eq!(calls, "cell ls dev --json\n");

    // a stopped box lists no cells: not running
    script(&w.env.base.join("bin/bento"), "#!/bin/sh\necho '[]'\n");
    w.start();
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, "up-one").unwrap()["live"], "not running");
    assert_eq!(find(&v, "gone-two").unwrap()["live"], "not running");
}
