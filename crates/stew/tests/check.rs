//! The pushed check (`scripts/inspect.sh`) run directly in a stew root of real clones: every
//! way of having work a `down` would lose must be a finding, what is safe must pass, the
//! check changes no ref and runs no hook, and a check that is stopped leaves no refs of
//! its own behind.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::Env;

struct T {
    env: Env,
    notes: PathBuf,
    a: PathBuf,
}

fn setup() -> T {
    let env = Env::new();
    let a = env.remote("a", &["main"], "main");
    env.remote("b", &["master"], "master");
    let notes = env.remote("notes", &["stew/x"], "stew/x");
    T { env, notes, a }
}

impl T {
    /// A stew root: `notes/` on `stew/x` and a clone of `a`.
    fn root(&self, name: &str) -> PathBuf {
        let root = self
            .env
            .base
            .join("roots")
            .join(name.replace([' ', '\'', '/'], "_"));
        fs::create_dir_all(&root).unwrap();
        for (remote, dir) in [(&self.notes, "notes"), (&self.a, "a")] {
            self.env
                .git(&root, &["clone", "-q", remote.to_str().unwrap(), dir]);
        }
        root
    }

    /// The check's output in `root`.
    fn check(&self, root: &Path, local: &str) -> String {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", stew::inspect::INSPECT, "stew", local])
            .current_dir(root);
        self.env.envs(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        stew::inspect::parse(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
        text
    }
}

/// Every ref of every repo (and submodule git dir) the check looks at, and whether a
/// FETCH_HEAD appeared.
fn refs(t: &T, root: &Path) -> String {
    let mut dirs = Vec::new();
    for repo in ["a", "notes"] {
        let git = root.join(repo).join(".git");
        if !git.is_dir() {
            continue;
        }
        let mut modules = vec![git.join("modules")];
        for w in fs::read_dir(git.join("worktrees")).into_iter().flatten() {
            modules.push(w.unwrap().path().join("modules"));
        }
        dirs.push(git);
        for m in modules {
            for d in fs::read_dir(m).into_iter().flatten() {
                dirs.push(d.unwrap().path());
            }
        }
    }
    let mut all = String::new();
    for dir in dirs {
        all.push_str(&format!("{}\n", dir.display()));
        all.push_str(&t.env.git(&dir, &["for-each-ref"]));
        all.push_str(&format!(
            "\nFETCH_HEAD {}\n",
            dir.join("FETCH_HEAD").exists()
        ));
    }
    all
}

/// Every way of having work a `down` would lose is a finding; the check changes nothing.
#[test]
fn the_pushed_check_finds_what_would_be_lost() {
    let t = setup();
    let outside = t.env.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let remote_a = t.a.clone();
    let cases: Vec<(&str, String, &str)> = vec![
        ("modified", "echo changed >> a/README".into(), "a: uncommitted changes"),
        ("staged", "echo n > a/n && git -C a add n".into(), "a: uncommitted changes"),
        ("untracked", "echo n > a/n".into(), "?? n"),
        ("untracked hidden by config", "git -C a config status.showUntrackedFiles no && echo n > a/n".into(), "?? n"),
        ("untracked in notes", "echo n > notes/n".into(), "notes: uncommitted"),
        ("stash", "echo changed >> a/README && git -C a stash -q".into(), "a: has a stash"),
        ("commit", "cd a && echo c > c && git add c && git commit -qm c".into(), "branch main has 1 commit(s) on no remote"),
        ("new branch", "cd a && git switch -qc side && echo c > c && git add c && git commit -qm c && git switch -q main".into(), "branch side has 1"),
        ("notes commit", "cd notes && echo c > c && git add c && git commit -qm c".into(), "notes: branch stew/"),
        ("detached", "cd a && git switch -q --detach && echo c > c && git add c && git commit -qm c".into(), "a detached HEAD has 1"),
        ("tag", "git -C a tag v9".into(), "tag v9 is on no remote"),
        ("annotated tag", "git -C a tag -a v9 -m v9".into(), "tag v9 is on no remote"),
        ("stray file", "echo x > notes.txt".into(), "notes.txt: not in a repo"),
        ("hidden dir", "mkdir .cache && echo x > .cache/f".into(), ".cache: not in a repo"),
        ("repo without remote", "git init -q c && cd c && echo c > c && git add c && git commit -qm c".into(), "c: branch main has 1 commit(s) and no remote"),
        ("remote inside the stew", "git init -q --bare keep.git && cd a && git remote add keep ../keep.git && echo c > c && git add c && git commit -qm c && git push -q keep main".into(), "branch main has 1 commit(s) on no remote"),
        ("faked tracking ref", "cd a && echo c > c && git add c && git commit -qm c && git update-ref refs/remotes/origin/main HEAD".into(), "branch main has 1 commit(s) on no remote"),
        ("deleted on the remote", "cd a && git switch -qc gone && echo c > c && git add c && git commit -qm c && git push -q -u origin gone && git push -q origin :gone".into(), "branch gone has 1"),
        ("unreachable remote", format!("cd a && git remote set-url origin {}/nowhere.git && git switch -qc w && echo c > c && git add c && git commit -qm c && git switch -q main", t.env.base.display()), "branch w has 2 commit(s) and no remote"),
        ("assume-unchanged", "cd a && git update-index --assume-unchanged README && echo changed >> README".into(), "assume-unchanged"),
        ("skip-worktree", "cd a && git update-index --skip-worktree README && echo changed >> README".into(), "skip-worktree"),
        ("merge in progress", "cd a && git switch -qc m && echo 1 > README && git commit -qam m && git switch -q main && echo 2 > README && git commit -qam n && git push -q origin main m && (git merge -q m >/dev/null 2>&1 || true)".into(), "in progress (MERGE_HEAD)"),
        ("worktree in the root", "git -C a worktree add -q ../wt -b wtb && echo x > wt/new".into(), "wt: uncommitted"),
        ("worktree elsewhere", format!("git -C a worktree add -q {}/wt-out -b wtb && echo x > {}/wt-out/new", outside.display(), outside.display()), "(worktree "),
        ("worktree detached commit", format!("git -C a worktree add -q --detach {}/wt-d && cd {}/wt-d && echo c > c && git add c && git commit -qm c", outside.display(), outside.display()), "a detached HEAD has 1"),
        ("submodule commit", format!("cd a && git -c protocol.file.allow=always submodule add -q {} sub && git commit -qm sub && git push -q && cd sub && echo s > s && git add s && git commit -qm s && cd .. && git add sub && git commit -qm bump && git push -q", remote_a.display()), "a/sub: branch main has 1 commit(s) on no remote"),
        ("submodule dirty", format!("cd a && git -c protocol.file.allow=always submodule add -q {} sub2 && git commit -qm sub && git push -q && echo s > sub2/new", remote_a.display()), "a/sub2: uncommitted"),
        ("notes gone", "rm -rf notes".into(), "notes: missing"),
        ("an unpushed tag in notes", "git -C notes tag n2".into(), "notes: tag n2 is on no remote"),
        // of the notes remote only notes/' own branch counts: another stew's is not fetched
        ("on another stew's branch only", "cd notes && git switch -qc side && echo s > s && git add s && git commit -qm s && git push -q origin side:stew/other && git switch -q stew/x".into(), "notes: branch side has 1 commit(s) on no remote"),
        // the check's own fetch must not rewrite or prune what it checks
        ("prune tags by config", "cd a && git config fetch.prune true && git config fetch.pruneTags true && echo c > c && git add c && git commit -qm c && git tag v2 && git reset -q --hard HEAD~1".into(), "tag v2 is on no remote"),
        ("prune by the remote's config", "cd a && git config remote.origin.prune true && git config remote.origin.pruneTags true && git tag v2".into(), "tag v2 is on no remote"),
        ("a forced refspec into a branch", "cd a && git push -q origin main:other && git switch -qc other && echo c > c && git add c && git commit -qm wip && git switch -q main && git config --add remote.origin.fetch '+refs/heads/other:refs/heads/other'".into(), "branch other has 1 commit(s) on no remote"),
        ("a mirror refspec", "cd a && git switch -qc side && echo c > c && git add c && git commit -qm c && git switch -q main && git config remote.origin.fetch '+refs/*:refs/*'".into(), "branch side has 1"),
        ("a forced tag refspec", "cd a && git push -q origin main:refs/tags/v3 && echo c > c && git add c && git commit -qm c && git tag v3 && git reset -q --hard HEAD~1 && git config --add remote.origin.fetch '+refs/tags/*:refs/tags/*' && git config remote.origin.tagOpt --tags".into(), "tag v3 is on no remote"),
        ("a deinit'd submodule", format!("cd a && git -c protocol.file.allow=always submodule add -q {} sub3 && git commit -qm sub && git push -q && cd sub3 && echo s > s && git add s && git commit -qm s && cd .. && git add sub3 && git commit -qm bump && git push -q && git submodule -q deinit -f sub3", remote_a.display()), "a (module sub3): branch main has 1 commit(s) on no remote"),
        ("a worktree whose dir is gone", format!("git -C a worktree add -q --detach {o}/wt-g && cd {o}/wt-g && echo c > c && git add c && git commit -qm c && cd / && rm -rf {o}/wt-g", o = outside.display()), "(its dir is gone): a detached HEAD has 1"),
        ("a rebase in a worktree elsewhere", format!("git -C a worktree add -q {o}/wt-r -b wr && cd {o}/wt-r && echo 1 > f && git add f && git commit -qm f && git push -q origin wr && GIT_SEQUENCE_EDITOR='sed -i s/^pick/edit/' git rebase -q -i HEAD~1", o = outside.display()), "in progress (rebase-merge)"),
        ("a linked worktree's own ref", format!("git -C a worktree add -q --detach {o}/wt-k && cd {o}/wt-k && echo c > c && git add c && git commit -qm c && git update-ref refs/worktree/keep HEAD && git switch -q --detach origin/main", o = outside.display()), "wt-k): refs/worktree/keep has 1 commit(s) on no remote"),
        ("a submodule initialised in a linked worktree", format!("cd a && git -c protocol.file.allow=always submodule add -q {r} sub4 && git commit -qm sub && git push -q && git worktree add -q --detach {o}/wt-s && cd {o}/wt-s && git -c protocol.file.allow=always submodule -q update --init sub4 && cd sub4 && git switch -qc keep && echo s > s && git add s && git commit -qm s && git switch -q --detach HEAD~1", r = remote_a.display(), o = outside.display()), "a (module worktrees/wt-s/modules/sub4): branch keep has 1 commit(s) on no remote"),
        ("hooks are not run", format!("cd a && printf '#!/bin/sh\\ntouch {o}/hook-ran\\n' > .git/hooks/reference-transaction && chmod +x .git/hooks/reference-transaction && git config core.fsmonitor 'touch {o}/fsmonitor-ran; false' && echo c > c", o = outside.display()), "?? c"),
    ];
    for (name, script, expect) in &cases {
        let root = t.root(name);
        t.env.sh(&root, script);
        let before = refs(&t, &root);
        let out = t.check(&root, "outside");
        assert_eq!(refs(&t, &root), before, "{name}: the check changed refs");
        assert!(out.contains(expect), "{name}: wanted {expect:?} in\n{out}");
        assert!(
            out.contains("\nF ") || out.starts_with("F "),
            "{name}: {out}"
        );
        assert!(!outside.join("hook-ran").exists(), "{name}: ran a hook");
        assert!(
            !outside.join("fsmonitor-ran").exists(),
            "{name}: ran the repo's fsmonitor"
        );
    }
}

/// What the check must let through: work that is on a remote that survives.
#[test]
fn the_pushed_check_passes_what_is_safe() {
    let t = setup();
    let outside = t.env.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let backup = t.env.base.join("backup.git");
    t.env.git(
        &t.env.base,
        &["init", "-q", "--bare", backup.to_str().unwrap()],
    );
    let cases: Vec<(&str, String)> = vec![
        ("clean", String::new()),
        // stew.lock is stew's own: `down` commits it
        ("a staged stew.lock", "cd notes && echo x > stew.lock && git add stew.lock".into()),
        ("a pushed tag in notes", "cd notes && git tag -a n1 -m n1 && git push -q origin n1".into()),
        ("a changed stew.lock", "cd notes && echo x > stew.lock && git add stew.lock && git commit -qm l && git push -q && echo y > stew.lock".into()),
        ("ignored files", "printf 'target/\\n' > a/.git/info/exclude && mkdir a/target && echo x > a/target/out".into()),
        ("pushed to another remote outside", format!("cd a && git remote add backup {} && git switch -qc b2 && echo c > c && git add c && git commit -qm c && git push -q backup b2", backup.display())),
        ("a branch behind its remote", "cd a && git branch old HEAD && git switch -q old".into()),
        ("merged and deleted on the remote", "cd a && git switch -qc done && echo c > c && git add c && git commit -qm c && git push -q origin done:main && git push -q origin done && git push -q origin :done".into()),
        ("symlink to outside", format!("ln -s {} link", outside.display())),
        ("an empty dir", "mkdir scratch".into()),
        ("a reference repo with nothing of its own", format!("git clone -q {} ref", t.env.base.join("remotes/b.git").display())),
        ("remote tags", "cd a && git tag t1 && git push -q origin t1".into()),
        ("only an upstream remote", "git -C a remote rename origin upstream".into()),
        ("an ignored nested clone of a pushed repo", format!("printf 'deps/\\n' >> a/.git/info/exclude && mkdir a/deps && git clone -q {} a/deps/b", t.env.base.join("remotes/b.git").display())),
        ("a deinit'd submodule with all pushed", format!("cd a && git -c protocol.file.allow=always submodule add -q {} sub && git commit -qm sub && git push -q && git submodule -q deinit -f sub", t.env.base.join("remotes/a.git").display())),
        ("pruning config", "cd a && git config fetch.prune true && git config fetch.pruneTags true && git config --add remote.origin.fetch '+refs/*:refs/*'".into()),
        ("a pruned worktree", format!("git -C a worktree add -q {}/wt-gone -b wg && git -C a push -q origin wg && rm -rf {}/wt-gone", outside.display(), outside.display())),
    ];
    for (name, script) in &cases {
        let root = t.root(name);
        if !script.is_empty() {
            t.env.sh(&root, script);
        }
        let out = t.check(&root, "outside");
        assert!(!out.contains("F "), "{name}: must pass\n{out}");
    }
}

/// In a box nothing local survives, and neither does a git server in the box itself.
#[test]
fn remotes_on_the_box_itself_die_with_it() {
    let t = setup();
    let root = t.env.base.join("root");
    fs::create_dir_all(root.join("r")).unwrap();
    t.env
        .git(&root, &["clone", "-q", t.notes.to_str().unwrap(), "notes"]);
    t.env.git(&root.join("r"), &["init", "-q"]);
    fs::write(root.join("r/f"), "x").unwrap();
    t.env.git(&root.join("r"), &["add", "f"]);
    t.env.git(&root.join("r"), &["commit", "-qm", "f"]);
    for (name, url) in [
        ("lo", "http://127.0.0.1:9/x.git"),
        ("name", "ssh://git@localhost/x.git"),
        ("v6", "http://[::1]:9/x.git"),
        ("scp", "git@localhost:x.git"),
        ("far", "https://example.invalid/x.git"),
        ("path", t.a.to_str().unwrap()),
    ] {
        t.env.git(&root.join("r"), &["remote", "add", name, url]);
    }
    let out = t.check(&root, "none");
    for name in ["lo", "name", "v6", "scp", "path"] {
        assert!(
            out.contains(&format!("W r: remote {name} (")),
            "{name}: {out}"
        );
    }
    assert!(out.contains("is removed with the stew"), "{out}");
    assert!(!out.contains("remote far ("), "{out}");
    assert!(out.contains("W r: cannot fetch far"), "{out}");
    assert!(
        out.contains("branch main has 1 commit(s) and no remote"),
        "{out}"
    );
}

/// A check stopped mid-fetch (the hub's timeout: SIGTERM to its group) removes the refs it
/// fetched so far.
#[test]
fn a_stopped_check_leaves_no_refs() {
    let t = setup();
    let root = t.root("stopped");
    let a = root.join("a");
    // two remotes: the first fetches, the second hangs
    t.env.git(&a, &["remote", "rename", "origin", "a-good"]);
    t.env
        .git(&a, &["remote", "add", "b-slow", t.a.to_str().unwrap()]);
    t.env.git(
        &a,
        &[
            "config",
            "remote.b-slow.uploadpack",
            "sleep 60; git-upload-pack",
        ],
    );
    assert_eq!(
        t.env.git(&a, &["remote"]),
        "a-good\nb-slow",
        "fetched in this order"
    );
    let mut cmd = Command::new("sh");
    cmd.args(["-c", stew::inspect::INSPECT, "stew", "outside"])
        .current_dir(&root);
    t.env.envs(&mut cmd);
    let started = std::time::Instant::now();
    let res = stew::driver::run_command(cmd, None, Some(Duration::from_secs(3)));
    assert!(res.is_err(), "the check should have been stopped");
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(
        t.env.git(&a, &["for-each-ref", "refs/stew-pushed-check/"]),
        "",
        "refs left behind"
    );
}
