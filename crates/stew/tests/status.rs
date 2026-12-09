//! `status` and `repo ls` on scratch remotes: the board by state, placement, blocked, done
//! stews older than two weeks hidden, a `stew.yaml` that does not read reported, one stew in
//! full; where a stew is placed comes from the sites (one `bento cell ls` per site, against
//! a stand-in bento), and a site that can't be asked places nothing; a box is warned only about
//! its own branch.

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
    common::stews(v).into_iter().find(|s| s["id"] == id)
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
    branch(&w, "broken-yak", "state: [\n", None, 1);
    branch(&w, "stateless-yak", "title: No state\n", None, 1);
    w.start();

    let r = w.ok(&["status"]);
    let board = r.stdout;
    let want_active = format!(
        "active\n  {id}  Port forwarding  [n/t]  [blocked: {later}]\n    Forward websockets.\n    repos: a@main\n    - 2026-11-28 ws works\n"
    );
    assert!(board.contains(&want_active), "{board}");
    // a stew.yaml that does not read: listed first, broken, with why
    assert!(board.starts_with("broken\n"), "{board}");
    assert!(board.contains("  broken-yak    [stew.yaml: "), "{board}");
    assert!(
        board.contains("  stateless-yak    [stew.yaml has no `state:`]\n"),
        "{board}"
    );
    assert!(
        board.contains(&format!("backlog\n  {later}  Later\n")),
        "{board}"
    );
    assert!(
        board.contains("done\n  fresh-done  Fresh\n    - closed\n"),
        "{board}"
    );
    assert!(!board.contains("old-done"), "{board}");

    // the same board for every view: the states in order, each with its stews
    let v = json(&w, &["status", "--json"]);
    let states: Vec<&str> = v["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["broken", "active", "backlog", "done"]);
    let broken = find(&v, "broken-yak").unwrap();
    assert_eq!(broken["state"], "broken");
    assert!(
        broken["error"].as_str().unwrap().starts_with("stew.yaml: "),
        "{broken}"
    );
    let s = find(&v, &id).unwrap();
    assert_eq!(s["state"], "active");
    assert_eq!(
        (&s["site"], &s["live"]),
        (&Value::from("n/t"), &Value::from("up"))
    );
    // connected: nothing keeps it from being reached
    assert_eq!(s["problem"], Value::Null);
    assert_eq!(s["blocked"], serde_json::json!([later]));
    assert_eq!(s["repos"][0]["branch"], "main");
    assert_eq!(find(&v, &later).unwrap()["site"], Value::Null);
    assert!(find(&v, "old-done").is_none());

    // one stew in full, a hidden one too
    let full = w.ok(&["status", &id]).stdout;
    assert!(full.starts_with(&format!("{id}  Port forwarding\nstate    active\nplaced   n/t\nblocked  {later}\nneeds    {later}\n")), "{full}");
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
        board.contains(&format!("[n/t, done: stew down {id}]")),
        "{board}"
    );

    let repos = w.ok(&["repo", "ls"]).stdout;
    assert_eq!(repos, format!("a  {}\n", a.display()));
}

/// A stew that is up has its repos as they are now (each clone, then notes/): the branch or
/// a detached commit, changed files, commits on no remote (against the upstream, else any
/// remote ref); no fetch. Read at most every 30 s, and again after a command on it; a stew
/// that is not placed has its lock only.
#[test]
fn repo_state_of_an_up_stew() {
    let w = World::new("");
    let [a, b, c] = ["a", "b", "c"].map(|n| w.env.remote(n, &["main"], "main"));
    let later = w.new_stew(&["--backlog", a.to_str().unwrap()]);
    let id = w.new_stew(&[
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        c.to_str().unwrap(),
    ]);
    let root = w.root(&id);
    w.sh(
        &root,
        "cd a && git checkout -qb feature/x && git commit -q --allow-empty -m x && touch new",
    );
    w.sh(&root, "cd b && git commit -q --allow-empty -m y");
    w.sh(&root, "cd c && git checkout -q --detach");
    w.sh(&root, "cd notes && git commit -q --allow-empty -m z");
    let short = w.git(&root.join("c"), &["rev-parse", "--short", "HEAD"]);
    let want = |c_dirty: bool, notes_ahead: u32| {
        serde_json::json!([
            {"name": "a", "branch": "feature/x", "detached": false, "dirty": true, "ahead": 1,
             "remote": a.to_str().unwrap()},
            {"name": "b", "branch": "main", "detached": false, "dirty": false, "ahead": 1,
             "upstream": "origin/main", "remote": b.to_str().unwrap()},
            {"name": "c", "branch": short, "detached": true, "dirty": c_dirty, "ahead": 0,
             "remote": c.to_str().unwrap()},
            {"name": "notes", "branch": format!("stew/{id}"), "detached": false, "dirty": false,
             "ahead": notes_ahead, "upstream": format!("origin/stew/{id}"),
             "remote": w.notes.to_str().unwrap()},
        ])
    };
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, &id).unwrap()["clones"], want(false, 1));
    assert!(find(&v, &later).unwrap()["clones"].is_null());
    let full = w.ok(&["status", &id]).stdout;
    assert!(
        full.contains("  now: feature/x, changed, 1 not pushed\n")
            && full.contains(&format!("  now: detached {short}, clean\n"))
            && full.contains(&format!("repo     notes  now: stew/{id}, 1 not pushed\n")),
        "{full}"
    );

    // within 30 s: what was read; after a command on it, read again
    w.sh(&root, "touch c/new");
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, &id).unwrap()["clones"], want(false, 1));
    w.ok(&["set", &id, "state=backlog"]);
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, &id).unwrap()["clones"], want(true, 2));
}

/// Where a stew is placed is what the sites list, one `cell ls` for a bento site: `up`, or
/// `down` while its box is stopped. A place named like a stew without a branch is said once.
/// A site that can't be asked places nothing (status warns,
/// `new` and `up` refuse naming it); a stew listed by two sites is an error naming both.
#[test]
fn placement_is_what_the_sites_say() {
    let mut w = World::new("  b: {driver: bento, box: dev}\n");
    let bin = w.env.base.join("bin");
    let log = w.env.base.join("bento.log");
    let bento = |ls: &str, code: i32| {
        script(
            &bin.join("bento"),
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\ncase \"$1 $2\" in\n'cell ls') echo '{ls}' ;;\nesac\nexit {code}\n",
                log.display()
            ),
        );
    };
    let cells = |state: &str| {
        format!(
            r#"[{{"name": "up-one", "dir": "/workspace/up-one", "state": "{state}"}}, {{"name": "lost-cat", "dir": "/workspace/lost-cat", "state": "{state}"}}, {{"name": "scratch", "dir": "/workspace/scratch", "state": "{state}"}}]"#
        )
    };
    bento(&cells("up"), 0);
    w.path.push(bin.clone());
    branch(&w, "up-one", "state: active\n", None, 0);
    branch(&w, "gone-two", "state: backlog\n", None, 0);
    w.start();
    let r = w.ok(&["status", "--json"]);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(find(&v, "up-one").unwrap()["site"], "n/b");
    assert_eq!(find(&v, "up-one").unwrap()["live"], "up");
    assert!(find(&v, "gone-two").unwrap()["site"].is_null());
    assert!(find(&v, "lost-cat").is_none() && find(&v, "scratch").is_none());
    // one `cell ls` (up-one's repos are asked of its cell)
    let calls = fs::read_to_string(&log).unwrap();
    assert!(calls.starts_with("cell ls dev --json\n"), "{calls}");
    assert_eq!(calls.matches("cell ls").count(), 1, "{calls}");
    let warned =
        |r: &common::Run, what: &str| r.stderr.lines().filter(|l| l.contains(what)).count();
    assert_eq!(warned(&r, "lost-cat looks like a stew"), 1, "{}", r.stderr);
    assert_eq!(warned(&r, "scratch"), 0, "{}", r.stderr);

    // a stopped box still lists its cells
    bento(&cells("down"), 0);
    let v = json(&w, &["status", "--json"]);
    assert_eq!(find(&v, "up-one").unwrap()["site"], "n/b");
    assert_eq!(find(&v, "up-one").unwrap()["live"], "down");

    // a site that can't be asked: nothing placed there as far as status knows, and nothing
    // that would place a stew goes ahead
    bento("", 125);
    let r = w.ok(&["status", "--json"]);
    let v: Value = serde_json::from_str(&r.stdout).unwrap();
    assert!(find(&v, "up-one").unwrap()["site"].is_null());
    assert!(r.stderr.contains("site b: bento cell ls"), "{}", r.stderr);
    for args in [&["up", "gone-two"][..], &["new", "--title", "x"]] {
        let r = w.stew(args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert!(r.stderr.contains("site b ("), "{args:?}: {}", r.stderr);
    }
    assert!(!w.stews.join("gone-two").exists());

    // listed by two sites: an error naming both
    bento(&cells("up"), 0);
    fs::create_dir_all(w.stews.join("up-one")).unwrap();
    let r = w.stew(&["up", "up-one"]);
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("each of b and t"), "{}", r.stderr);
    let r = w.ok(&["status"]);
    assert!(r.stderr.contains("each of b and t"), "{}", r.stderr);
}

/// From a box, status warns only about the caller's own branch (a `stew.yaml` or
/// `stew.lock` that does not read); the sites' warnings go to every caller, and the host
/// gets every branch's, each named. The board is the same for both.
#[test]
fn a_box_is_warned_about_its_own_branch() {
    let mut w = World::new("  b: {driver: bento, box: dev}\n");
    let bin = w.env.base.join("bin");
    script(
        &bin.join("bento"),
        "#!/bin/sh\ncase \"$1 $2\" in\n'cell ls') echo '[{\"name\": \"lost-cat\", \"dir\": \"/workspace/lost-cat\", \"state\": \"up\"}]' ;;\nesac\n",
    );
    w.path.push(bin);
    branch(&w, "own-yak", "state: active\n", None, 0);
    w.sh(
        &w.env.base.join("hand/own-yak"),
        &format!(
            "printf 'x: [\\n' > stew.lock && git add . && git commit -qm lock && git push -q {} HEAD:refs/heads/stew/own-yak",
            w.notes.display()
        ),
    );
    branch(&w, "broken-yak", "state: [\n", None, 0);
    branch(&w, "fine-yak", "state: backlog\n", None, 0);
    w.start();
    // where a process of own-yak runs: its notes/ clone
    let cell = w.env.base.join("cell");
    w.git(
        &w.env.base,
        &[
            "clone",
            "-q",
            "-b",
            "stew/own-yak",
            w.notes.to_str().unwrap(),
            cell.join("notes").to_str().unwrap(),
        ],
    );
    let site = "site b: lost-cat looks like a stew";

    let host = w.ok(&["status"]);
    for what in [
        "stew/own-yak: stew.lock",
        "stew/broken-yak: stew.yaml",
        site,
    ] {
        assert!(host.stderr.contains(what), "{what}: {}", host.stderr);
    }
    let boxed = w.stew_box(&["status"], &cell);
    assert_eq!(boxed.code, 0, "{}", boxed.stderr);
    assert!(
        boxed.stderr.contains("stew/own-yak: stew.lock") && boxed.stderr.contains(site),
        "{}",
        boxed.stderr
    );
    assert!(!boxed.stderr.contains("broken-yak"), "{}", boxed.stderr);
    assert_eq!(boxed.stdout, host.stdout);
    // in no stew: no branch's warnings
    let none = w.stew_box(&["status"], &w.env.base);
    assert_eq!(none.code, 0, "{}", none.stderr);
    assert!(
        !none.stderr.contains("-yak:") && none.stderr.contains(site),
        "{}",
        none.stderr
    );
}

/// The board never waits on the network. With the notes remote hung (it accepts and never
/// answers): status answers from the mirror as last fetched, saying it is fetching, within
/// the grace on the daemon's first call and at once after; a command stuck on the mirror
/// (`set`, behind the refresher's fetch, then fetching itself) doesn't hold it up either.
#[test]
fn board_never_waits_on_the_notes_remote() {
    use std::net::TcpListener;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    let mut w = World::new("");
    branch(&w, "slow-otter", "title: Slow\nstate: backlog\n", None, 0);
    assert!(find(&json(&w, &["status", "--json"]), "slow-otter").is_some());

    let hung = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = hung.local_addr().unwrap().port();
    let conns = Arc::new(AtomicUsize::new(0));
    let seen = conns.clone();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for c in hung.incoming() {
            held.push(c);
            seen.fetch_add(1, Ordering::SeqCst);
        }
    });
    let config = w.env.home.join(".config/stew/config.yaml");
    let text = fs::read_to_string(&config).unwrap();
    let text = text.replace(
        &format!("artifacts: {}", w.notes.display()),
        &format!("artifacts: http://127.0.0.1:{port}/notes.git"),
    );
    fs::write(&config, text).unwrap();
    w.start();

    let fast = |within: Duration| {
        let t = Instant::now();
        let r = w.ok(&["status", "--json"]);
        assert!(t.elapsed() < within, "status took {:?}", t.elapsed());
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert!(find(&v, "slow-otter").is_some(), "{v}");
        assert!(r.stderr.contains("fetching the notes repo"), "{}", r.stderr);
    };
    // the first call waits the grace (2 s) for the daemon's first fetch, then answers
    fast(Duration::from_secs(4));
    common::wait_for("the refresher's fetch", 10, || {
        conns.load(Ordering::SeqCst) >= 1
    });
    fast(Duration::from_secs(1));

    // `set` waits for the mirror (the refresher's fetch has it), then fetches under it
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_stew"));
    cmd.args(["set", "slow-otter", "state=active"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    w.env.envs(&mut cmd);
    cmd.env("STEW_HUB", &w.socket);
    let _set = common::Kid(cmd.spawn().unwrap());
    common::wait_for("set to be stuck", 10, || {
        let v = json(&w, &["status", "--json"]);
        find(&v, "slow-otter").unwrap()["busy"] == "setting its state"
    });
    fast(Duration::from_secs(1));
}
