//! The core on the host driver against scratch remotes: `new` (placed and backlog), the lock
//! hook, `up`/`down` and back, `down` refusing unpushed work, `repo add` and `repo drop`, a box
//! socket of a host site, `set` and `down --done`. The hub's hc core is not running here: connecting a stew is a warning.

mod common;

use std::fs;
use std::path::Path;

use common::World;

fn today() -> String {
    let out = std::process::Command::new("date")
        .args(["-u", "+%F"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The files on a stew's notes branch.
fn tree(w: &World, id: &str) -> Vec<String> {
    let names = w.git(
        &w.notes,
        &["ls-tree", "--name-only", &format!("refs/heads/stew/{id}")],
    );
    names.lines().map(String::from).collect()
}

fn head(w: &World, dir: &Path) -> String {
    w.git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn new_placed_and_backlog() {
    let w = World::new("");
    let a = w.env.remote("a", &["main", "dev"], "dev");
    let a_url = a.to_str().unwrap();
    let day = today();

    // placed, with a title and a repo: on its default branch, the hook in place
    let id = w.new_stew(&[a_url, "--title", "Port: it's forwarding"]);
    let (one, two) = id.split_once('-').unwrap();
    assert!(
        one.bytes().all(|b| b.is_ascii_lowercase()) && !two.contains('-'),
        "{id}"
    );
    assert_eq!(
        w.file(&id, "stew.yaml").unwrap(),
        "state: active\ntitle: 'Port: it''s forwarding'\n"
    );
    assert_eq!(w.file(&id, "LOG.md").unwrap(), format!("- {day} created\n"));
    // the first lock: the repo; its branch and commit come with the first notes commit
    let first = format!("- name: 'a'\n  remote: '{a_url}'\n");
    assert_eq!(w.file(&id, "stew.lock").unwrap(), first);
    assert_eq!(tree(&w, &id), ["LOG.md", "stew.lock", "stew.yaml"]);
    let root = w.root(&id);
    assert_eq!(w.git(&root.join("a"), &["branch", "--show-current"]), "dev");
    assert_eq!(
        w.git(&root.join("notes"), &["branch", "--show-current"]),
        format!("stew/{id}")
    );
    let hooks = w.git(&root.join("notes"), &["config", "core.hooksPath"]);
    assert!(hooks.ends_with("notes/.git/stew-hooks"), "{hooks}");
    assert!(Path::new(&hooks).join("pre-commit").is_file());
    assert_eq!(w.sh(&root.join("notes"), "git status --porcelain"), "");
    assert_eq!(w.placed()[&id]["site"], "n/t");

    // backlog, nothing else: only the branch, `state: backlog`, no title, no lock
    let bare = w.new_stew(&["--backlog"]);
    assert_eq!(w.file(&bare, "stew.yaml").unwrap(), "state: backlog\n");
    assert_eq!(tree(&w, &bare), ["LOG.md", "stew.yaml"]);
    assert!(!w.root(&bare).exists());
    assert!(w.placed().get(&bare).is_none());

    // backlog with a repo: the first lock, no clone anywhere
    let planned = w.new_stew(&["--backlog", "--title", "Later", a_url]);
    assert_eq!(
        w.file(&planned, "stew.yaml").unwrap(),
        "state: backlog\ntitle: 'Later'\n"
    );
    assert_eq!(w.file(&planned, "stew.lock").unwrap(), first);
    assert!(!w.root(&planned).exists());

    // with a brief, from inside a stew: `from` is the caller's
    let brief = w.env.base.join("brief.md");
    fs::write(&brief, "Do the thing.\n").unwrap();
    let r = w.stew_in(
        &["new", "--backlog", "--brief", brief.to_str().unwrap()],
        &root.join("a"),
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let child = r.stdout.trim();
    assert_eq!(
        w.file(child, "stew.yaml").unwrap(),
        format!("state: backlog\nfrom: {id}\n")
    );
    assert_eq!(
        w.file(child, "LOG.md").unwrap(),
        format!("- {day} created from {id}\n")
    );
    assert_eq!(w.file(child, "BRIEF.md").unwrap(), "Do the thing.\n");

    // what is refused before anything is made
    let before = w.git(&w.notes, &["for-each-ref"]);
    for args in [
        &["new", "--backlog", "--site", "t2"][..],
        &["new", "unknown-name"],
        &["new", "--site", "nope"],
        &["new", a_url, a_url],
    ] {
        let r = w.stew(args);
        assert_ne!(r.code, 0, "{args:?} must fail");
    }
    assert_eq!(w.git(&w.notes, &["for-each-ref"]), before);
    // a repo that can't be cloned: the stew exists, not placed
    let r = w.stew(&["new", "/nowhere/x.git"]);
    assert_ne!(r.code, 0);
    assert!(
        r.stderr.contains("exists, but placing it failed"),
        "{}",
        r.stderr
    );
}

/// No `sites:`: no site. `new` makes backlog stews only, what places one refuses saying so
/// (before anything is made), and status and `repo ls` work. Several sites and no
/// `default_site:`: a placing command names one.
#[test]
fn sites_and_the_default() {
    let w = World::without_sites();
    let id = w.new_stew(&["--backlog", "--title", "Later"]);
    let before = w.git(&w.notes, &["for-each-ref"]);
    for args in [
        &["new"][..],
        &["new", "--site", "bento"],
        &["up", &id],
        &["up", &id, "--site", "bento"],
    ] {
        let r = w.stew(args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.stderr);
        assert!(
            r.stderr.contains("no site is configured"),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert_eq!(w.git(&w.notes, &["for-each-ref"]), before);
    let r = w.ok(&["status"]);
    assert!(
        r.stdout.contains(&format!("backlog\n  {id}  Later\n")),
        "{}",
        r.stdout
    );
    assert!(r.stderr.is_empty(), "{}", r.stderr);
    w.ok(&["repo", "ls"]);

    // two sites and no `default_site:` (`site:` is no key): what places a stew names one
    let config = w.env.home.join(".config/stew/config.yaml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str(&format!(
        "site: s1\nsites:\n  s1: {{driver: host, root: {d}/s1}}\n  s2: {{driver: host, root: {d}/s2}}\n",
        d = w.env.base.display()
    ));
    fs::write(&config, text).unwrap();
    for args in [&["new"][..], &["up", &id]] {
        let r = w.stew(args);
        assert_eq!(r.code, 1, "{args:?}: {}", r.stderr);
        assert!(
            r.stderr.contains("several (s1, s2)"),
            "{args:?}: {}",
            r.stderr
        );
    }
    w.ok(&["up", &id, "--site", "s2"]);
    assert_eq!(w.placed()[&id]["site"], "n/s2");
}

/// Every notes commit records the clones beside `notes/` as they are: branch and commit,
/// no branch when detached, a clone made by hand too; with `commit -a` as well.
#[test]
fn the_lock_hook() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let b = w.env.remote("b", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    let notes = root.join("notes");
    let lock = || w.git(&notes, &["show", "HEAD:stew.lock"]) + "\n";

    w.sh(
        &root,
        "cd a && git switch -qc feature && echo x > x && git add x && git commit -qm x",
    );
    w.sh(
        &notes,
        "echo plan > PLAN.md && git add PLAN.md && git commit -qm plan",
    );
    let a_head = head(&w, &root.join("a"));
    assert_eq!(
        lock(),
        format!(
            "- name: 'a'\n  remote: '{}'\n  branch: 'feature'\n  commit: '{a_head}'\n",
            a.display()
        )
    );
    assert_eq!(w.sh(&notes, "git status --porcelain"), "");

    // a commit of some paths only leaves the lock to the next whole commit, and the index
    // as it was
    w.sh(&root, "cd a && echo y > y && git add y && git commit -qm y");
    w.sh(
        &notes,
        "echo more >> PLAN.md && git commit -qm part -- PLAN.md",
    );
    assert!(lock().contains(&a_head), "{}", lock());
    assert_eq!(w.sh(&notes, "git status --porcelain"), "");
    let a_head = head(&w, &root.join("a"));

    // detached, and a clone made by hand
    w.sh(&root, "git -C a switch -q --detach");
    w.git(&root, &["clone", "-q", b.to_str().unwrap(), "b"]);
    w.sh(&notes, "echo more >> PLAN.md && git commit -qam more");
    let b_head = head(&w, &root.join("b"));
    assert_eq!(
        lock(),
        format!(
            "- name: 'a'\n  remote: '{}'\n  commit: '{a_head}'\n- name: 'b'\n  remote: '{}'\n  branch: 'main'\n  commit: '{b_head}'\n",
            a.display(),
            b.display()
        )
    );
    assert_eq!(w.sh(&notes, "git status --porcelain"), "");
    // the hook never runs into what is beside notes/: a's own refs are untouched
    assert_eq!(head(&w, &root.join("a")), a_head);

    // the remote as configured, never what a url.<x>.insteadOf rewrites it to
    w.git(
        &root.join("a"),
        &[
            "config",
            "url.http://rewritten.invalid/a.insteadOf",
            a.to_str().unwrap(),
        ],
    );
    w.sh(&notes, "echo more >> PLAN.md && git commit -qam rewritten");
    assert!(
        lock().contains(&format!("remote: '{}'", a.display())),
        "{}",
        lock()
    );
    assert!(!lock().contains("rewritten.invalid"), "{}", lock());

    // a stew.yaml that does not read is not committed (it would take the stew off the board)
    let out = w.sh(
        &notes,
        "echo 'summary: Two parts: one' >> stew.yaml && git add stew.yaml && if git commit -qm bad 2>err; then echo committed; else echo refused; fi; cat err",
    );
    assert!(out.starts_with("refused\n"), "{out}");
    assert!(out.contains("not committed: stew.yaml:"), "{out}");
    assert!(out.contains("needs quotes"), "{out}");
    w.sh(
        &notes,
        "sed -i \"s/^summary: .*/summary: 'Two parts: one'/\" stew.yaml && git commit -qam quoted",
    );
    assert!(
        w.git(&notes, &["show", "HEAD:stew.yaml"])
            .contains("summary: 'Two parts: one'")
    );
}

#[test]
fn up_down_up_rebuilds_from_the_lock() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap(), "--title", "Round trip"]);
    let root = w.root(&id);

    // work on a branch of its own, pushed; notes pushed
    w.sh(
        &root,
        "cd a && git switch -qc feat && echo 1 > f && git add f && git commit -qm f && git push -q -u origin feat",
    );
    w.sh(
        &root.join("notes"),
        "echo n > n.md && git add n.md && git commit -qm n && git push -q",
    );
    let r = w.ok(&["down", &id]);
    assert!(!root.exists(), "{}", r.stderr);
    assert!(w.placed().get(&id).is_none());
    assert!(w.file(&id, "stew.lock").unwrap().contains("branch: 'feat'"));
    // its stew.yaml is people's: never written again
    assert_eq!(
        w.file(&id, "stew.yaml").unwrap(),
        "state: active\ntitle: 'Round trip'\n"
    );

    // the branch moved on its remote meanwhile: its head wins over the locked commit
    let other = w.env.base.join("other");
    w.git(
        &w.env.base,
        &[
            "clone",
            "-q",
            "-b",
            "feat",
            a.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    w.sh(
        &other,
        "echo 2 > g && git add g && git commit -qm g && git push -q",
    );
    let feat = w.git(&a, &["rev-parse", "feat"]);
    let r = w.ok(&["up", &id]);
    assert_eq!(
        w.git(&root.join("a"), &["branch", "--show-current"]),
        "feat"
    );
    assert_eq!(head(&w, &root.join("a")), feat, "{}", r.stderr);
    assert!(root.join("notes/n.md").is_file());
    assert!(
        w.git(&root.join("notes"), &["config", "core.hooksPath"])
            .ends_with("stew-hooks")
    );
    assert_eq!(w.placed()[&id]["site"], "n/t");

    // up again: placed already, only reconnected; elsewhere: refused
    w.ok(&["up", &id]);
    let r = w.stew(&["up", &id, "--site", "t2"]);
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("placed on t"), "{}", r.stderr);

    // a lock branch gone from the remote: the default branch, with a warning; a detached
    // HEAD comes back at its commit; on another site
    let main_head = w.git(&a, &["rev-parse", "main"]);
    w.sh(
        &root,
        "git -C a switch -q --detach origin/main && git -C a branch -q -D feat",
    );
    w.git(
        &root,
        &["clone", "-q", "-b", "feat", a.to_str().unwrap(), "a2"],
    );
    w.sh(
        &root,
        "git -C notes commit -q --allow-empty -m lock && git -C notes push -q",
    );
    w.ok(&["down", &id]);
    w.git(&a, &["branch", "-D", "feat"]);
    let r = w.ok(&["up", &id, "--site", "t2"]);
    let root2 = w.env.base.join("stews2").join(&id);
    assert!(r.stderr.contains("a2: branch feat is gone"), "{}", r.stderr);
    assert_eq!(head(&w, &root2.join("a2")), main_head);
    assert_eq!(
        w.git(&root2.join("a2"), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(head(&w, &root2.join("a")), main_head);
    assert_eq!(w.git(&root2.join("a"), &["branch", "--show-current"]), "");
    assert_eq!(w.placed()[&id]["site"], "n/t2");

    assert_ne!(w.stew(&["up", "no-such"]).code, 0);
}

/// `down` refuses whatever it would lose and leaves the stew placed; `--force` takes it
/// down anyway. The last lock is committed and pushed by `down` itself.
#[test]
fn down_refuses_unpushed_work() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    for (script, expect) in [
        (
            "echo x > a/new",
            "a: uncommitted changes or untracked files",
        ),
        (
            "cd a && echo x > y && git add y && git commit -qm y",
            "a: branch main has 1 commit(s) on no remote",
        ),
        (
            "cd notes && echo x > y && git add y && git commit -qm y",
            "notes: branch stew/",
        ),
        ("echo x > stray", "stray: not in a repo"),
    ] {
        w.sh(&root, script);
        let r = w.stew(&["down", &id]);
        assert_eq!(r.code, 2, "{script}: {}", r.stderr);
        assert!(r.stderr.contains(expect), "{script}: {}", r.stderr);
        assert!(root.join("a").exists() && w.placed().get(&id).is_some());
        // put right: everything pushed (or gone)
        w.sh(
            &root,
            "rm -f a/new stray; (cd a && git push -q origin main); (cd notes && git push -q)",
        );
    }
    // a clean stew goes; a commit since the last notes push is locked by `down`
    w.sh(
        &root,
        "cd a && git switch -qc late && git push -q -u origin late",
    );
    w.ok(&["down", &id]);
    let lock = w.file(&id, "stew.lock").unwrap();
    assert!(lock.contains("branch: 'late'"), "{lock}");
    let subject = w.git(
        &w.notes,
        &["log", "-1", "--format=%s", &format!("stew/{id}")],
    );
    assert_eq!(subject, "stew: lock");

    // on a host only the stew's hc core is stopped: what still runs in the root is said
    w.ok(&["up", &id]);
    let mut running = common::Kid(
        std::process::Command::new("sleep")
            .arg("60")
            .current_dir(&root)
            .spawn()
            .unwrap(),
    );
    let r = w.ok(&["down", &id]);
    assert!(
        r.stderr
            .contains(&format!("processes still run in {}", root.display()))
            && r.stderr.contains(&running.0.id().to_string()),
        "{}",
        r.stderr
    );
    let _ = running.0.kill();

    // --force: what is lost is said
    w.ok(&["up", &id]);
    w.sh(&root, "echo x > a/lost");
    let r = w.ok(&["down", "--force", &id]);
    assert!(r.stderr.contains("lost (--force)"), "{}", r.stderr);
    assert!(!root.exists());
    // not placed: nothing to take down
    assert_ne!(w.stew(&["down", &id]).code, 0);
}

/// `repo add` by URL and by the name of a repo some stew's lock has; from the host with an id,
/// in a stew without.
#[test]
fn add_by_url_and_name() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let x = w.env.remote("x/app", &["main"], "main");
    let y = w.env.remote("y/app", &["main"], "main");
    // used repos: a, x/app and y/app, from the locks of backlog stews
    w.new_stew(&["--backlog", a.to_str().unwrap(), x.to_str().unwrap()]);
    w.new_stew(&["--backlog", y.to_str().unwrap()]);
    let id = w.new_stew(&[]);
    let root = w.root(&id);

    w.ok(&["repo", "add", &id, "a"]);
    assert_eq!(
        w.git(&root.join("a"), &["remote", "get-url", "origin"]),
        a.to_str().unwrap()
    );
    let r = w.stew(&["repo", "add", &id, "app"]);
    assert!(r.stderr.contains("give owner/name"), "{}", r.stderr);
    w.ok(&["repo", "add", &id, "x/app"]);
    assert_eq!(
        w.git(&root.join("app"), &["remote", "get-url", "origin"]),
        x.to_str().unwrap()
    );
    let r = w.stew(&["repo", "add", &id, "nothing"]);
    assert!(r.stderr.contains("give its URL"), "{}", r.stderr);
    // in the stew: its own, by URL
    let b = w.env.remote("b", &["main"], "main");
    let r = w.stew_in(&["repo", "add", b.to_str().unwrap()], &root.join("notes"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(root.join("b/README").is_file());
    // a dir taken, a stew not placed
    assert_ne!(w.stew(&["repo", "add", &id, b.to_str().unwrap()]).code, 0);
    assert_ne!(w.stew(&["repo", "add", "not-placed", "a"]).code, 0);
    // outside any stew, no id: which stew?
    let r = w.stew(&["repo", "add", "a"]);
    assert!(r.stderr.contains("which stew"), "{}", r.stderr);
}

/// A box socket whose site is no box takes nothing (what a site of boxes takes:
/// `tests/bento.rs`).
#[test]
fn a_box_socket_of_a_host_site_takes_nothing() {
    let mut w = World::new("");
    w.box_site = "t".into();
    w.start();
    let id = w.new_stew(&[]);
    for args in [&["status"][..], &["new"], &["up", &id], &["repo", "ls"]] {
        let r = w.stew_box(args, &w.root(&id));
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert!(r.stderr.contains("site t is no box"), "{}", r.stderr);
    }
    assert_eq!(w.placed().as_object().unwrap().len(), 1);
}

/// `down`'s last lock is the hub's commit on the branch's tip on the remote: a push the
/// remote rejects refuses `down` and leaves the stew placed; a remote whose lock changed
/// meanwhile is no conflict; nothing of notes/ is touched.
#[test]
fn the_last_lock_is_pushed_or_down_refuses() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    let notes = root.join("notes");
    w.sh(
        &root,
        "git -C a switch -qc y && git -C a push -q -u origin y",
    );
    let before = head(&w, &notes);
    let hook = w.notes.join("hooks/pre-receive");
    common::script(&hook, "#!/bin/sh\necho no >&2\nexit 1\n");
    let r = w.stew(&["down", &id]);
    assert_ne!(r.code, 0);
    assert!(
        r.stderr.contains("writing its last lock failed"),
        "{}",
        r.stderr
    );
    assert!(root.exists() && w.placed().get(&id).is_some());
    assert_eq!(head(&w, &notes), before);
    assert_eq!(w.sh(&notes, "git status --porcelain"), "");
    fs::remove_file(&hook).unwrap();
    let other = w.env.base.join("other");
    w.sh(
        &w.env.base,
        &format!(
            "git clone -q -b stew/{id} {} other && cd other && echo theirs > stew.lock && git commit -qam theirs && git push -q",
            w.notes.display()
        ),
    );
    w.ok(&["down", &id]);
    assert!(w.file(&id, "stew.lock").unwrap().contains("branch: 'y'"));
    assert!(other.exists());
}

/// The hook can leave stew.lock staged (a commit that then does not happen); `down` counts
/// it as its own and commits it.
#[test]
fn a_lock_left_staged_is_no_finding() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    w.sh(
        &root,
        "git -C a switch -qc y && git -C a push -q -u origin y",
    );
    // an empty message aborts the commit after the hook ran
    w.sh(
        &root,
        "git -C notes commit -q --allow-empty -m '' 2>/dev/null; true",
    );
    assert!(
        w.sh(&root.join("notes"), "git status --porcelain")
            .contains("stew.lock")
    );
    w.ok(&["down", &id]);
    assert!(w.file(&id, "stew.lock").unwrap().contains("branch: 'y'"));
}

/// A stew is placed where its place is: a dir moved to another site's root is placed there,
/// with nothing recorded by the hub. `up` of a placed stew starts it, leaving what is in it
/// alone; `--site` naming another site is refused.
#[test]
fn a_place_is_a_placed_stew() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    w.sh(&root, "echo mine > notes/keep.txt");
    w.ok(&["up", &id]);
    assert_eq!(
        fs::read_to_string(root.join("notes/keep.txt")).unwrap(),
        "mine\n"
    );
    let r = w.stew(&["up", &id, "--site", "t2"]);
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("is placed on t"), "{}", r.stderr);

    // moved by hand to t2's root: placed on t2
    let elsewhere = w.env.base.join("stews2");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::rename(&root, elsewhere.join(&id)).unwrap();
    assert_eq!(w.placed()[&id]["site"], "n/t2");
    w.ok(&["up", &id]);
}

/// `repo drop`: a placed stew's clone goes after its own pushed check (its lock is the next
/// notes commit's, nothing of notes/ is pushed by it);
/// a stew that is not placed gets a new lock on its branch, which is how one with a repo that
/// is gone can be placed again.
#[test]
fn repo_drop() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let b = w.env.remote("b", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap(), b.to_str().unwrap()]);
    let root = w.root(&id);

    // pushed: dropped; an agent's notes commit not pushed stays so, and the next notes
    // commit's lock no longer names it
    let notes = root.join("notes");
    w.sh(&notes, "echo n > n && git add n && git commit -qm agent");
    let tip = w.git(&w.notes, &["rev-parse", &format!("stew/{id}")]);
    w.ok(&["repo", "drop", &id, "b"]);
    assert!(!root.join("b").exists());
    assert_eq!(w.git(&w.notes, &["rev-parse", &format!("stew/{id}")]), tip);
    w.sh(
        &notes,
        "echo m > m && git add m && git commit -qm more && git push -q",
    );
    let lock = w.file(&id, "stew.lock").unwrap();
    assert!(
        lock.contains("name: 'a'") && !lock.contains("name: 'b'"),
        "{lock}"
    );

    // unpushed work in it: refused, the clone stays; --force drops it; in the stew, its own
    w.sh(&root, "cd a && echo x > x && git add x && git commit -qm x");
    let r = w.stew_in(&["repo", "drop", "a"], &root.join("notes"));
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("a: branch main has 1 commit(s) on no remote"),
        "{}",
        r.stderr
    );
    assert!(root.join("a").exists());
    // what is not a clone of it
    assert_ne!(w.stew(&["repo", "drop", &id, "nothing"]).code, 0);
    assert_ne!(w.stew(&["repo", "drop", &id, "notes"]).code, 0);
    let r = w.stew_in(&["repo", "drop", "--force", "a"], &root.join("notes"));
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!root.join("a").exists());
    w.sh(&notes, "git commit -q --allow-empty -m lock && git push -q");
    assert_eq!(w.file(&id, "stew.lock").unwrap(), "[]\n");

    // not placed, a locked repo gone: `up` says which and how out; `repo drop` writes the lock
    let gone = w.env.remote("gone", &["main"], "main");
    let later = w.new_stew(&["--backlog", a.to_str().unwrap(), gone.to_str().unwrap()]);
    fs::remove_dir_all(&gone).unwrap();
    let r = w.stew(&["up", &later]);
    assert_ne!(r.code, 0);
    assert!(
        r.stderr.contains("gone: ") && r.stderr.contains(&format!("stew repo drop {later} gone")),
        "{}",
        r.stderr
    );
    assert_ne!(w.stew(&["repo", "drop", &later, "nothing"]).code, 0);
    w.ok(&["repo", "drop", &later, "gone"]);
    let lock = w.file(&later, "stew.lock").unwrap();
    assert!(
        lock.contains("name: 'a'") && !lock.contains("gone"),
        "{lock}"
    );
    let subject = w.git(
        &w.notes,
        &["log", "-1", "--format=%s", &format!("stew/{later}")],
    );
    assert_eq!(subject, "stew: lock without gone");
    w.ok(&["up", &later]);
    assert!(w.root(&later).join("a/README").is_file());
}

/// `stew set <id> state=…` changes the `state:` line alone. Not placed: a commit on its
/// branch through the hub's mirror. Placed: a commit in its notes/, pushed from there, with
/// no hook and no other file; refused on a changed stew.yaml or a push that does not go
/// (notes/ as it was), left unpushed when notes/ was ahead already. A deleted stew is not
/// on the board, says nothing, is shown by its id, comes back with another state and is not
/// placed before; while placed it can't be deleted.
#[test]
fn set_the_state() {
    let w = World::new("");
    let subject = |id: &str| {
        w.git(
            &w.notes,
            &["log", "-1", "--format=%s", &format!("stew/{id}")],
        )
    };

    // not placed: a hand-kept stew.yaml keeps every other byte
    let later = w.new_stew(&["--backlog", "--title", "Later"]);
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
    let kept = "# mine\nstate: backlog   # was\ntitle: 'Later'\nsummary: s\n";
    fs::write(other.join("stew.yaml"), kept).unwrap();
    w.sh(&other, "git commit -qam kept && git push -q");
    w.ok(&["set", &later, "state=active"]);
    assert_eq!(
        w.file(&later, "stew.yaml").unwrap(),
        kept.replace("backlog", "active")
    );
    assert_eq!(subject(&later), "stew: state active");
    for (args, says) in [
        (&["set", &later, "title=x"][..], "the keys: state"),
        (
            &["set", &later, "state=parked"],
            "not one of backlog, active, done, deleted",
        ),
        (&["set", &later, "state"], "not KEY=VALUE"),
    ] {
        let r = w.stew(args);
        assert_ne!(r.code, 0, "{args:?}");
        assert!(r.stderr.contains(says), "{args:?}: {}", r.stderr);
    }

    // deleted: hidden and silent (a lock that does not read too), shown by its id
    w.ok(&["set", &later, "state=deleted"]);
    w.sh(
        &other,
        "git pull -q && printf 'x: [\\n' > stew.lock && git add stew.lock && git commit -qm lock && git push -q",
    );
    let r = w.ok(&["status"]);
    assert!(
        !r.stdout.contains(&later) && !r.stderr.contains(&later),
        "{}{}",
        r.stdout,
        r.stderr
    );
    let v: serde_json::Value = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
    assert!(common::stews(&v).iter().all(|s| s["id"] != later.as_str()));
    let full = w.ok(&["status", &later]).stdout;
    assert!(full.contains("state    deleted\n"), "{full}");
    let r = w.stew(&["up", &later]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.contains(&format!(
            "set its state back first: stew set {later} state=backlog"
        )),
        "{}",
        r.stderr
    );
    assert!(!w.root(&later).exists());
    w.ok(&["set", &later, "state=backlog"]);
    let r = w.ok(&["status"]);
    assert!(
        r.stdout.contains(&format!("backlog\n  {later}  Later\n"))
            && r.stderr.contains(&format!("stew/{later}: stew.lock")),
        "{}{}",
        r.stdout,
        r.stderr
    );

    // placed: committed in notes/ and pushed from there, nothing else touched
    let id = w.new_stew(&["--title", "Placed"]);
    let notes = w.root(&id).join("notes");
    w.sh(&notes, "echo x > mine && echo y > staged && git add staged");
    w.ok(&["set", &id, "state=backlog"]);
    assert_eq!(
        fs::read_to_string(notes.join("stew.yaml")).unwrap(),
        "state: backlog\ntitle: 'Placed'\n"
    );
    assert_eq!(
        head(&w, &notes),
        w.git(&w.notes, &["rev-parse", &format!("stew/{id}")])
    );
    assert_eq!(subject(&id), "stew: state backlog");
    assert_eq!(tree(&w, &id), ["LOG.md", "stew.yaml"]);
    let status = "A  staged\n?? mine";
    assert_eq!(w.git(&notes, &["status", "--porcelain"]), status);
    assert_eq!(
        w.git(&notes, &["status", "-sb"]).lines().next().unwrap(),
        format!("## stew/{id}...origin/stew/{id}")
    );

    // a changed stew.yaml: refused, nothing changed
    w.sh(&notes, "echo 'summary: x' >> stew.yaml");
    let r = w.stew(&["set", &id, "state=done"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("not committed"), "{}", r.stderr);
    w.sh(&notes, "git checkout -q stew.yaml");
    assert!(
        w.file(&id, "stew.yaml")
            .unwrap()
            .starts_with("state: backlog\n")
    );

    // a push that does not go: refused, notes/ as it was
    let before = head(&w, &notes);
    let hook = w.notes.join("hooks/pre-receive");
    common::script(&hook, "#!/bin/sh\necho no >&2\nexit 1\n");
    let r = w.stew(&["set", &id, "state=done"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("could not push"), "{}", r.stderr);
    assert_eq!(head(&w, &notes), before);
    assert_eq!(w.git(&notes, &["status", "--porcelain"]), status);
    assert!(
        fs::read_to_string(notes.join("stew.yaml"))
            .unwrap()
            .starts_with("state: backlog\n")
    );
    fs::remove_file(&hook).unwrap();

    // notes/ ahead of its remote: committed there, not pushed (nothing else goes along)
    w.sh(&notes, "git commit -q --allow-empty -m mine");
    let remote = w.git(&w.notes, &["rev-parse", &format!("stew/{id}")]);
    let r = w.ok(&["set", &id, "state=active"]);
    assert!(
        r.stderr.contains(&format!(
            "committed in notes/, not pushed: notes/ is 2 commits ahead (stew push {id})"
        )),
        "{}",
        r.stderr
    );
    assert_eq!(
        w.git(&w.notes, &["rev-parse", &format!("stew/{id}")]),
        remote
    );
    assert_eq!(
        w.git(&notes, &["log", "-2", "--format=%s"]),
        "stew: state active\nmine"
    );
    w.sh(&notes, "git push -q");

    // deleted while placed: refused
    let r = w.stew(&["set", &id, "state=deleted"]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("take it down first"), "{}", r.stderr);
    assert!(
        w.file(&id, "stew.yaml")
            .unwrap()
            .starts_with("state: active\n")
    );
}

/// `down --done` closes a stew: its state is done in the hub's last commit, beside the
/// lock; a refused `down` leaves the state alone, and `up` keeps the state it finds.
#[test]
fn down_done_closes_it() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap(), "--title", "Closing"]);
    let root = w.root(&id);
    w.sh(&root, "cd a && echo x > x && git add x && git commit -qm x");
    let r = w.stew(&["down", "--done", &id]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(root.exists());
    assert_eq!(
        w.file(&id, "stew.yaml").unwrap(),
        "state: active\ntitle: 'Closing'\n"
    );
    w.sh(&root, "git -C a push -q");

    w.ok(&["down", "--done", &id]);
    assert!(!root.exists());
    assert_eq!(
        w.file(&id, "stew.yaml").unwrap(),
        "state: done\ntitle: 'Closing'\n"
    );
    assert!(w.file(&id, "stew.lock").unwrap().contains("branch: 'main'"));
    let tip = format!("stew/{id}");
    assert_eq!(
        w.git(&w.notes, &["log", "-1", "--format=%s", &tip]),
        "stew: lock, state done"
    );
    assert_eq!(
        w.git(&w.notes, &["diff", "--name-only", &format!("{tip}^"), &tip]),
        "stew.lock\nstew.yaml"
    );

    w.ok(&["up", &id]);
    assert!(root.join("a/x").is_file());
    assert!(
        w.file(&id, "stew.yaml")
            .unwrap()
            .starts_with("state: done\n")
    );
    assert!(
        fs::read_to_string(root.join("notes/stew.yaml"))
            .unwrap()
            .starts_with("state: done\n")
    );
}

/// `stew push <id>` and `stew pull <id>` of a stew that is up: each clone, then notes/, on
/// its branch, a line each, never forced. Push: to its upstream, or (none) under its own
/// name with its upstream set; a detached HEAD skipped; changed files named; a rejected push
/// refuses (2). Pull: fetched, then fast-forward only; diverged, or changed files in the
/// way: left as they are. A stew that is not placed: refused.
#[test]
fn push_and_pull() {
    let w = World::new("");
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|n| w.env.remote(n, &["main"], "main"));
    let urls = [&a, &b, &c, &d].map(|r| r.to_str().unwrap().to_string());
    let id = w.new_stew(&[&urls[0], &urls[1], &urls[2], &urls[3]]);
    let root = w.root(&id);
    // someone else's commit on d's main, and on notes' branch
    let elsewhere = |remote: &str, branch: &str, file: &str| {
        let dir = w.env.base.join("elsewhere");
        let _ = fs::remove_dir_all(&dir);
        w.git(
            &w.env.base,
            &["clone", "-q", "-b", branch, remote, dir.to_str().unwrap()],
        );
        w.sh(
            &dir,
            &format!(
                "echo theirs >> {file} && git add {file} && git commit -qm theirs && git push -q"
            ),
        );
    };
    elsewhere(&urls[3], "main", "README");
    w.sh(&root, "cd a && git commit -q --allow-empty -m a");
    w.sh(
        &root,
        "cd b && git checkout -qb feature/y && git commit -q --allow-empty -m b",
    );
    w.sh(&root, "cd c && git checkout -q --detach");
    w.sh(
        &root,
        "cd d && git commit -q --allow-empty -m d && touch mine",
    );
    let short = w.git(&root.join("c"), &["rev-parse", "--short", "HEAD"]);

    let r = w.stew(&["push", &id]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(
        r.stdout,
        format!(
            "a: pushed\nb: pushed (new on origin, its upstream)\nc: skipped: detached HEAD at {short}\nd: rejected: fetch first; not committed: mine\nnotes: nothing to push\n"
        )
    );
    assert_eq!(
        w.git(&a, &["rev-parse", "main"]),
        w.git(&root.join("a"), &["rev-parse", "HEAD"])
    );
    assert_eq!(
        w.git(&b, &["rev-parse", "feature/y"]),
        w.git(&root.join("b"), &["rev-parse", "HEAD"])
    );
    assert_eq!(
        w.git(&root.join("b"), &["rev-parse", "--abbrev-ref", "@{u}"]),
        "origin/feature/y"
    );

    // pull: fast-forwards around changed files git need not touch, leaves the rest
    elsewhere(&urls[0], "main", "README");
    elsewhere(&urls[1], "feature/y", "README");
    elsewhere(w.notes.to_str().unwrap(), &format!("stew/{id}"), "LOG.md");
    w.sh(&root, "touch a/new && echo mine >> b/README");
    let r = w.stew(&["pull", &id]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let lines: Vec<&str> = r.stdout.lines().collect();
    assert_eq!(
        lines[..4],
        [
            "a: fast-forwarded (1 commits)",
            "b: left: not fast-forwarded: Your local changes to the following files would be overwritten by merge:",
            &format!("c: skipped: detached HEAD at {short}"),
            "d: left: diverged (1 ahead, 1 behind)",
        ],
        "{}",
        r.stdout
    );
    assert_eq!(lines[4..], ["notes: fast-forwarded (1 commits)"]);
    assert!(root.join("a/new").exists());
    assert!(
        fs::read_to_string(root.join("notes/LOG.md"))
            .unwrap()
            .ends_with("theirs\n")
    );
    assert!(w.sh(&root, "cat b/README").ends_with("mine\n"));

    // nothing left to push: all of it said, exit 0
    w.sh(
        &root,
        "rm a/new d/mine && git -C d reset -q --hard origin/main && git -C b checkout -q README",
    );
    let r = w.ok(&["push", &id]);
    assert_eq!(
        r.stdout,
        format!(
            "a: nothing to push\nb: nothing to push\nc: skipped: detached HEAD at {short}\nd: nothing to push\nnotes: nothing to push\n"
        )
    );

    let later = w.new_stew(&["--backlog"]);
    for what in ["push", "pull"] {
        let r = w.stew(&[what, &later]);
        assert_eq!(r.code, 2, "{}", r.stderr);
        assert!(r.stderr.contains("is not placed"), "{}", r.stderr);
    }
}
