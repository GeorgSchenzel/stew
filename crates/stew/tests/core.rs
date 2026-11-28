//! The core on the host driver against scratch remotes: `new` (placed and backlog), the lock
//! hook, `up`/`down` and back, `down` refusing unpushed work, `repo add` and `repo drop`, the protocol
//! version, and what the boxes' socket refuses. The hub's hc core is not running here: connecting a stew is a warning.

mod common;

use std::fs;
use std::path::Path;

use common::World;
use stew::proto::{Call, ErrorKind, Reply, Request};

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
    let dev = w.git(&a, &["rev-parse", "dev"]);
    assert_eq!(
        w.file(&id, "stew.lock").unwrap(),
        format!("- name: 'a'\n  remote: '{a_url}'\n  branch: 'dev'\n  commit: '{dev}'\n")
    );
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
    assert_eq!(w.placed()[&id]["site"], "t");

    // backlog, nothing else: only the branch, `state: backlog`, no title, no lock
    let bare = w.new_stew(&["--backlog"]);
    assert_eq!(w.file(&bare, "stew.yaml").unwrap(), "state: backlog\n");
    assert_eq!(tree(&w, &bare), ["LOG.md", "stew.yaml"]);
    assert!(!w.root(&bare).exists());
    assert!(w.placed().get(&bare).is_none());

    // backlog with a repo: the first lock from the remote, no clone anywhere
    let planned = w.new_stew(&["--backlog", "--title", "Later", a_url]);
    assert_eq!(
        w.file(&planned, "stew.yaml").unwrap(),
        "state: backlog\ntitle: 'Later'\n"
    );
    assert!(w.file(&planned, "stew.lock").unwrap().contains(&dev));
    assert!(!w.root(&planned).exists());

    // with a brief, from inside a stew: `from` is the caller's
    let brief = w.env.base.join("brief.md");
    fs::write(&brief, "Do the thing.\n").unwrap();
    let r = w.stew_in(
        &["new", "--backlog", "--brief", brief.to_str().unwrap()],
        &root.join("a"),
        None,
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
        &["new", "/nowhere/x.git"],
        &["new", "unknown-name"],
        &["new", "--site", "nope"],
        &["new", a_url, a_url],
    ] {
        let r = w.stew(args);
        assert_ne!(r.code, 0, "{args:?} must fail");
    }
    assert_eq!(w.git(&w.notes, &["for-each-ref"]), before);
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
    assert_eq!(w.placed()[&id]["site"], "t");

    // up again: placed already, only reconnected and its hook set again (a stew placed by
    // an older stew gets this one's); elsewhere: refused
    let hook = root.join("notes/.git/stew-hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    w.ok(&["up", &id]);
    assert!(
        std::fs::read_to_string(&hook)
            .unwrap()
            .contains("stew.lock"),
        "the hook is set again"
    );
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
    assert_eq!(w.placed()[&id]["site"], "t2");

    // no such stew; an old branch without `state:` is not one
    assert_ne!(w.stew(&["up", "no-such"]).code, 0);
    let old = w.env.base.join("old");
    w.sh(
        &w.env.base,
        &format!(
            "git init -q {o} && cd {o} && printf 'id: old-k3fq\\ntitle: Old\\n' > stew.yaml && git add . && git commit -qm old && git push -q {n} HEAD:refs/heads/stew/old-k3fq",
            o = old.display(),
            n = w.notes.display()
        ),
    );
    let r = w.stew(&["up", "old-k3fq"]);
    assert!(r.stderr.contains("no `state:`"), "{}", r.stderr);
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
    let r = w.stew_in(
        &["repo", "add", b.to_str().unwrap()],
        &root.join("notes"),
        None,
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(root.join("b/README").is_file());
    // a dir taken, a stew not placed
    assert_ne!(w.stew(&["repo", "add", &id, b.to_str().unwrap()]).code, 0);
    assert_ne!(w.stew(&["repo", "add", "not-placed", "a"]).code, 0);
    // outside any stew, no id: which stew?
    let r = w.stew(&["repo", "add", "a"]);
    assert!(r.stderr.contains("which stew"), "{}", r.stderr);
}

/// A request of another protocol version is refused, saying to rebuild.
#[test]
fn other_protocol_versions_are_refused() {
    let w = World::new("");
    use std::io::{BufRead, BufReader, Write};
    let conn = std::os::unix::net::UnixStream::connect(&w.socket).unwrap();
    (&conn)
        .write_all(b"{\"version\":6,\"call\":\"status\"}\n")
        .unwrap();
    let mut line = String::new();
    BufReader::new(&conn).read_line(&mut line).unwrap();
    let reply: Reply = serde_json::from_str(&line).unwrap();
    match reply {
        Reply::Error { kind, message } => {
            assert_eq!(kind, ErrorKind::Refused);
            assert!(message.contains("rebuild"), "{message}");
        }
        r => panic!("not refused: {r:?}"),
    }
    // this build's own: answered
    let req = Request::new(Call::Down {
        id: "no-such".into(),
        force: false,
    });
    match stew::proto::call_with(&w.socket, &req, |_| {}).unwrap() {
        Reply::Error { kind, message } => {
            assert_eq!(kind, ErrorKind::Fail);
            assert!(message.contains("not placed"), "{message}");
        }
        r => panic!("{r:?}"),
    }
}

/// The boxes' socket takes only a short list, and nothing on a site that is no sandbox:
/// from a stew placed on a host site (as a box could claim to be), every call that would
/// change it or place, start or stop anything is refused; a backlog stew and status work.
#[test]
fn the_box_socket_refuses() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    let refused = |args: &[&str], what: &str| {
        let r = w.stew_box(args, &root);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert!(r.stderr.contains(what), "{args:?}: {}", r.stderr);
    };
    let not_from_a_box = "is not available from a box";
    refused(&["down", &id], not_from_a_box);
    refused(&["down", "--force", &id], not_from_a_box);
    refused(&["new", "--site", "t"], not_from_a_box);
    refused(&["up", &id, "--site", "t2"], not_from_a_box);
    refused(&["repo", "drop", "--force", "a"], not_from_a_box);
    refused(&["export"], not_from_a_box);
    refused(&["skills"], not_from_a_box);
    refused(&["exec", &id, "--", "true"], not_from_a_box);
    refused(&["enter", &id], not_from_a_box);
    refused(&["attach", &format!("{id}/claude-1")], not_from_a_box);
    // its own site is no sandbox: nothing placed, started or changed there
    let own_site = "only on the caller's own site";
    refused(&["agent", &id, "hi"], own_site);
    refused(&["new"], own_site);
    refused(&["up", &id], own_site);
    refused(&["repo", "drop", "a"], "no sandbox");
    refused(&["repo", "add", a.to_str().unwrap()], "no sandbox");
    assert!(root.join("a/README").is_file());
    // outside any stew it is no better
    let r = w.stew_box(&["new"], &w.env.base);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains(own_site), "{}", r.stderr);

    // what changes no site works
    let backlog = w.stew_box(&["new", "--backlog", "--title", "later"], &root);
    assert_eq!(backlog.code, 0, "{}", backlog.stderr);
    let later = backlog.stdout.trim();
    assert_eq!(
        w.file(later, "stew.yaml").unwrap(),
        format!("state: backlog\ntitle: 'later'\nfrom: {id}\n")
    );
    let r = w.stew_box(&["status", "--json"], &root);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stdout.contains(later) && r.stdout.contains(&id),
        "{}",
        r.stdout
    );
    assert_eq!(w.stew_box(&["repo", "ls"], &root).code, 0);
    // and the host's socket still takes everything
    w.ok(&["down", &id]);
}

/// `down`'s last lock: notes/ brought up to its remote first, stew's lock committed on top,
/// pushed and checked to be on the remote; or it fails, leaving no commit of its own behind:
/// an unreachable remote, notes/ off its branch, a push the remote rejects. A remote whose
/// lock changed meanwhile is no conflict.
#[test]
fn the_last_lock_is_pushed_or_down_refuses() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    let notes = root.join("notes");
    let lock = || {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", stew::inspect::LOCK, "stew", "commit", &id])
            .current_dir(&root);
        w.env.envs(&mut cmd);
        let out = cmd.output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let no_rebase = || {
        assert!(
            !notes.join(".git/rebase-merge").exists() && !notes.join(".git/rebase-apply").exists()
        );
    };
    let tip = || w.git(&w.notes, &["rev-parse", &format!("stew/{id}")]);

    // unreachable: fails, no commit of its own left
    w.sh(
        &root,
        "git -C a switch -qc x && git -C a push -q -u origin x",
    );
    let url = w.git(&notes, &["remote", "get-url", "origin"]);
    let nowhere = w.env.base.join("nowhere.git");
    w.git(
        &notes,
        &["remote", "set-url", "origin", nowhere.to_str().unwrap()],
    );
    let before = head(&w, &notes);
    let (code, err) = lock();
    assert_ne!(code, 0, "{err}");
    assert_eq!(head(&w, &notes), before);
    no_rebase();
    w.git(&notes, &["remote", "set-url", "origin", &url]);

    // the remote's stew.lock changed meanwhile: notes/ follows it, then stew's own lock
    let other = w.env.base.join("other");
    w.git(
        &w.env.base,
        &[
            "clone",
            "-q",
            "-b",
            &format!("stew/{id}"),
            &url,
            other.to_str().unwrap(),
        ],
    );
    w.sh(
        &other,
        "echo theirs > stew.lock && git commit -qam theirs && git push -q",
    );
    let (code, err) = lock();
    assert_eq!(code, 0, "{err}");
    no_rebase();
    assert_eq!(head(&w, &notes), tip());
    assert!(w.file(&id, "stew.lock").unwrap().contains("branch: 'x'"));
    assert_eq!(w.sh(&notes, "git status --porcelain"), "");

    // off its branch
    w.sh(&notes, "git switch -q --detach");
    let (code, err) = lock();
    assert_ne!(code, 0);
    assert!(
        err.contains(&format!("a detached HEAD, not stew/{id}")),
        "{err}"
    );
    w.sh(&notes, &format!("git switch -q stew/{id}"));

    // through `down`: a push the remote rejects is a refusal, the stew stays placed, and
    // nothing of stew's is left in notes/
    let hook = w.notes.join("hooks/pre-receive");
    common::script(&hook, "#!/bin/sh\necho no >&2\nexit 1\n");
    w.sh(
        &root,
        "git -C a switch -qc y && git -C a push -q -u origin y",
    );
    let r = w.stew(&["down", &id]);
    assert_ne!(r.code, 0);
    assert!(
        r.stderr.contains("writing its last lock failed"),
        "{}",
        r.stderr
    );
    assert!(root.exists() && w.placed().get(&id).is_some());
    assert_eq!(head(&w, &notes), tip());
    fs::remove_file(&hook).unwrap();
    // and once more the remote's lock changed meanwhile: `down` goes through
    w.sh(
        &other,
        "git pull -q && echo again > stew.lock && git commit -qam again && git push -q",
    );
    w.ok(&["down", &id]);
    assert!(w.file(&id, "stew.lock").unwrap().contains("branch: 'y'"));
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
/// with nothing recorded by the hub. `up` of a placed stew starts it and sets the notes hook
/// again, leaving what is in it alone; `--site` naming another site is refused.
#[test]
fn a_place_is_a_placed_stew() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    w.sh(
        &root,
        "echo mine > notes/keep.txt && git -C notes config --unset core.hooksPath",
    );
    let r = w.ok(&["up", &id]);
    assert!(r.stderr.contains("starting it on t"), "{}", r.stderr);
    assert_eq!(
        fs::read_to_string(root.join("notes/keep.txt")).unwrap(),
        "mine\n"
    );
    assert!(
        w.git(&root.join("notes"), &["config", "core.hooksPath"])
            .ends_with("stew-hooks")
    );
    let r = w.stew(&["up", &id, "--site", "t2"]);
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("is placed on t"), "{}", r.stderr);

    // moved by hand to t2's root: placed on t2
    let elsewhere = w.env.base.join("stews2");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::rename(&root, elsewhere.join(&id)).unwrap();
    assert_eq!(w.placed()[&id]["site"], "t2");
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
    let r = w.stew_in(&["repo", "drop", "a"], &root.join("notes"), None);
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
    let r = w.stew_in(&["repo", "drop", "--force", "a"], &root.join("notes"), None);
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

/// clone.sh changes nothing in a place that is not this stew's: notes/ a clone of its own
/// (not a dir inside another repo) of the notes remote on stew/<id>, each repo dir a clone
/// of its own; anything else refuses (exit 3). Through `up` of a placed stew, that is a
/// warning that the hook was not set again.
#[test]
fn clone_refuses_a_place_that_is_not_the_stews() {
    let w = World::new("");
    let a = w.env.remote("a", &["main"], "main");
    let id = w.new_stew(&[a.to_str().unwrap()]);
    let root = w.root(&id);
    let notes = root.join("notes");
    let url = w.git(&notes, &["remote", "get-url", "origin"]);
    let clone = |what: &str| {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", stew::inspect::CLONE, "stew", &url, &id, "hook"])
            .args(["a", a.to_str().unwrap(), "", ""])
            .current_dir(&root);
        w.env.envs(&mut cmd);
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(3), "{what}: {err}");
        assert!(err.contains(what), "{what}: {err}");
    };

    // notes/ no repo, in a stews dir that is inside another repo: that repo is untouched
    w.git(&w.stews, &["init", "-q"]);
    let outer = fs::read_to_string(w.stews.join(".git/config")).unwrap();
    let saved = w.env.base.join("saved-notes");
    fs::rename(&notes, &saved).unwrap();
    fs::create_dir(&notes).unwrap();
    clone("notes/ is there but is not a git clone of its own");
    let r = w.ok(&["up", &id]);
    assert!(
        r.stderr.contains("the notes hook was not set again")
            && r.stderr
                .contains("notes/ is there but is not a git clone of its own"),
        "{}",
        r.stderr
    );
    assert_eq!(
        fs::read_to_string(w.stews.join(".git/config")).unwrap(),
        outer
    );
    assert!(!w.stews.join(".git/stew-hooks").exists());
    fs::remove_dir(&notes).unwrap();
    fs::rename(&saved, &notes).unwrap();

    // another branch; another remote; a repo dir that is no clone
    w.sh(&notes, "git switch -qc other");
    clone("notes/ is on other, not stew/");
    w.sh(&notes, &format!("git switch -q stew/{id}"));
    w.git(
        &notes,
        &["remote", "set-url", "origin", "/elsewhere/notes.git"],
    );
    clone("notes/ is a clone of '/elsewhere/notes.git'");
    w.git(&notes, &["remote", "set-url", "origin", &url]);
    let saved = w.env.base.join("saved-a");
    fs::rename(root.join("a"), &saved).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    clone("a is there but is not a git clone of its own");
    fs::remove_dir(root.join("a")).unwrap();
    fs::rename(&saved, root.join("a")).unwrap();

    // all its own again: `up` sets the hook without a word
    let r = w.ok(&["up", &id]);
    assert!(!r.stderr.contains("not set again"), "{}", r.stderr);
}
