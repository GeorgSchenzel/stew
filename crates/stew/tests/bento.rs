//! A bento site against a stand-in bento whose cells are dirs: `new` makes a cell and
//! clones in it, status asks the site once, what a box asks is on its socket's site and
//! never what is the host's to ask, `down` checks as in a box (no local path
//! survives) and removes the cell, a stopped box's cells are still placed (`down`), the
//! export runs outside every cell and never boots the box, a stew's repos are asked of its
//! cell at most every 30 s.

mod common;

use std::fs;

use common::{World, script};

/// `bento` as stew's driver uses it, cells as dirs in `<its dir>/workspace`: `cell create`,
/// `rm`, `ls` (every dir, `up`, or `down` while the file `stopped` is there), `ports` (none),
/// `start`, and `exec` (in the cell's dir, or the workspace; `-w` mapped; a stopped box with
/// `--no-start` is 122, without it booted), each call logged. While the file `nobox` is
/// there, there is no box: `create` makes it, anything else is 121.
const BENTO: &str = r#"#!/bin/sh
d=$(cd "$(dirname "$0")" && pwd)
printf '%s\n' "$*" >>"$d/log"
ws=$d/workspace
if [ -f "$d/nobox" ]; then
	[ "$1" = create ] || exit 121
	rm -f "$d/nobox"
	exit 0
fi
mkdir -p "$ws"
state=up
[ -f "$d/stopped" ] && state=down
case $1 in
create) exit 123 ;;
cell)
	case $2 in
	create) mkdir "$ws/$4" || exit 123 ;;
	rm) rm -rf "${ws:?}/$4" ;;
	ls)
		printf '['
		sep=''
		for c in "$ws"/*/; do
			[ -d "$c" ] || continue
			n=$(basename "$c")
			printf '%s{"name": "%s", "dir": "/workspace/%s", "state": "%s"}' "$sep" "$n" "$n" "$state"
			sep=,
		done
		printf ']\n'
		;;
	ports) echo '[]' ;;
	stop) ;;
	esac
	;;
start) rm -f "$d/stopped" ;;
exec)
	shift 2
	dir=$ws
	while [ $# -gt 0 ]; do
		case $1 in
		--no-start)
			[ "$state" = up ] || exit 122
			shift
			;;
		--cell)
			dir=$ws/$2
			export HC_SESSION=stew-$2
			shift 2
			;;
		-w)
			dir=$ws${2#/workspace}
			shift 2
			;;
		--) shift && break ;;
		*) shift ;;
		esac
	done
	rm -f "$d/stopped"
	cd "$dir" && exec "$@"
	;;
*) exit 125 ;;
esac
"#;

#[test]
fn a_box_site() {
    let mut w = World::new("  b: {driver: bento, box: dev}\n");
    let bin = w.env.base.join("bin");
    script(&bin.join("bento"), BENTO);
    w.path.push(bin.clone());
    w.start();
    let calls = || {
        let text = fs::read_to_string(bin.join("log")).unwrap_or_default();
        let _ = fs::remove_file(bin.join("log"));
        text
    };
    let a = w.env.remote("a", &["main"], "main");

    let id = w.new_stew(&[a.to_str().unwrap(), "--site", "b"]);
    let cell = bin.join("workspace").join(&id);
    assert!(cell.join("a/README").is_file() && cell.join("notes/stew.yaml").is_file());
    let c = calls();
    assert!(
        c.starts_with(&format!(
            "cell ls dev --json\ncell create dev {id} -e HC_SESSION=stew-{id} -e XDG_RUNTIME_DIR=/var/run/hc\nexec dev --cell {id} -- sh -c "
        )),
        "{c}"
    );
    assert_eq!(w.placed()[&id]["site"], "n/b");
    calls();

    // status: one `cell ls` for the site
    let v: serde_json::Value = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
    assert_eq!(v["groups"][0]["stews"][0]["live"], "up");
    assert_eq!(calls().matches("cell ls").count(), 1);

    // its repos: asked of its cell once within 30 s (never booting the box), again after a
    // command on it; a stopped box's are not asked
    let repos = |c: &str| c.matches("# stew's repo state").count();
    w.ok(&["set", &id, "state=active"]);
    calls();
    for _ in 0..3 {
        w.ok(&["status", "--json"]);
    }
    w.ok(&["status", &id]);
    let c = calls();
    assert_eq!(repos(&c), 1, "{c}");
    assert!(
        c.contains(&format!(
            "exec dev --cell {id} --no-start -- sh -c # stew's repo state"
        )),
        "{c}"
    );
    w.ok(&["set", &id, "state=backlog"]);
    calls();
    let v: serde_json::Value = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
    assert_eq!(v["groups"][0]["stews"][0]["clones"][1]["name"], "notes");
    w.ok(&["status", "--json"]);
    assert_eq!(repos(&calls()), 1);
    w.ok(&["set", &id, "state=active"]);
    fs::write(bin.join("stopped"), "").unwrap();
    w.ok(&["status", "--json"]);
    assert_eq!(repos(&calls()), 0);
    // nor pushed or pulled
    let r = w.stew(&["push", &id]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("is down on b"), "{}", r.stderr);
    assert!(bin.join("stopped").exists());
    fs::remove_file(bin.join("stopped")).unwrap();

    // from inside the box, on its site's socket: `new` places on that site
    let r = w.stew_box(&["new", "--title", "sub"], &cell);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let sub = r.stdout.trim().to_string();
    assert_eq!(w.placed()[&sub]["site"], "n/b");
    assert_eq!(
        w.file(&sub, "stew.yaml").unwrap(),
        format!("state: active\ntitle: 'sub'\nfrom: {id}\n")
    );
    // push and pull from a box: its own stew only
    let r = w.stew_box(&["push", &id], &cell);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "a: nothing to push\nnotes: nothing to push\n");
    let r = w.stew_box(&["pull", &id], &cell);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "a: up to date\nnotes: up to date\n");
    for (args, cwd) in [
        (&["push", &sub][..], &cell),
        (&["pull", &sub], &cell),
        (&["push", &id], &w.env.base),
    ] {
        let r = w.stew_box(args, cwd);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert!(
            r.stderr.contains("from a box, only its own stew"),
            "{args:?}: {}",
            r.stderr
        );
    }
    // what is the host's to ask is not in a box's words
    let url = a.to_str().unwrap();
    for args in [
        &["down", &sub][..],
        &["down", "--force", &sub],
        &["new", "--site", "t"],
        &["up", &sub, "--site", "t2"],
        &["repo", "drop", "--force", "a"],
        &["export"],
        &["exec", &sub, "--", "true"],
        &["enter", &sub],
    ] {
        let r = w.stew_box(args, &cell);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert!(
            r.stderr.contains("not available from a box"),
            "{args:?}: {}",
            r.stderr
        );
    }
    // a stew on a host site: nothing a box asks reaches it, whatever stew the caller says
    // it runs in; its `new` lands on the socket's site all the same
    let host = w.new_stew(&[url]);
    let host_root = w.root(&host);
    for (args, cwd) in [
        (&["agent", &host, "hi"][..], &cell),
        (&["up", &host], &cell),
        (&["repo", "add", &host, url], &cell),
        (&["repo", "drop", &host, "a"], &cell),
        (&["repo", "drop", "a"], &host_root),
    ] {
        let r = w.stew_box(args, cwd);
        assert_ne!(r.code, 0, "{args:?}");
        assert!(
            r.stderr.contains("is placed on t"),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert!(host_root.join("a/README").is_file());
    let r = w.stew_box(&["new"], &host_root);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let claimed = r.stdout.trim().to_string();
    assert_eq!(w.placed()[&claimed]["site"], "n/b");
    // what changes no site works
    let r = w.stew_box(&["new", "--backlog", "--title", "later"], &cell);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let r = w.stew_box(&["status", "--json"], &cell);
    assert!(r.code == 0 && r.stdout.contains(&host), "{}", r.stderr);
    assert_eq!(w.stew_box(&["repo", "ls"], &cell).code, 0);
    for s in [&sub, &claimed, &host] {
        w.ok(&["down", "--force", s]);
    }
    calls();

    // in a box no local path survives: these remotes don't count, so `down` refuses
    let r = w.stew(&["down", &id]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(
        r.stderr.contains("no remote to check against"),
        "{}",
        r.stderr
    );
    assert!(cell.exists());
    calls();
    let r = w.ok(&["down", "--force", &id]);
    assert!(!cell.exists(), "{}", r.stderr);
    let c = calls();
    assert!(c.contains("exec dev -w /workspace -- sh -c "), "{c}");
    // nothing runs in the cell from the first check on: stopped before the export
    let stop = c
        .find(&format!("cell stop dev {id}\n"))
        .expect("the cell stopped");
    assert!(stop < c.find("exec dev -w /workspace").unwrap(), "{c}");
    // one stop: the cell's ends its hc core too
    assert!(!c.contains("server stop"), "{c}");
    assert!(c.ends_with(&format!("cell rm dev {id} --force\n")), "{c}");
    assert!(w.placed().get(&id).is_none());

    // placed again; the box stopped: still placed there, `down`, and `up` boots it
    w.ok(&["up", &id, "--site", "b"]);
    fs::write(bin.join("stopped"), "").unwrap();
    assert_eq!(w.placed()[&id]["live"], "down");
    let r = w.stew(&["up", &id, "--site", "t"]);
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("is placed on b"), "{}", r.stderr);
    calls();
    w.ok(&["up", &id]);
    let c = calls();
    assert!(
        c.starts_with("cell ls dev --json\nstart dev\ncell ls dev --json\n"),
        "{c}"
    );
    assert_eq!(w.placed()[&id]["live"], "up");

    // the hourly export never boots a box: a stopped one is skipped
    w.ok(&["export"]);
    assert!(calls().contains("exec dev --no-start -w /workspace -- sh -c "));
    fs::write(bin.join("stopped"), "").unwrap();
    let r = w.ok(&["export"]);
    assert!(r.stdout.contains("b: not running, skipped"), "{}", r.stdout);
    assert!(bin.join("stopped").exists());
}

/// A bento site whose box does not exist: what places a stew there (`new`, `up` of one no
/// site lists) makes the box first, nothing else does (status, `repo ls`, `export`, and
/// `down`, `exec`, `enter` of a stew that is on no site).
#[test]
fn the_box_is_made_when_a_stew_is_placed() {
    let mut w = World::new("  b: {driver: bento, box: dev}\n");
    let bin = w.env.base.join("bin");
    script(&bin.join("bento"), BENTO);
    fs::write(bin.join("nobox"), "").unwrap();
    w.path.push(bin.clone());
    w.start();
    let calls = || {
        let text = fs::read_to_string(bin.join("log")).unwrap_or_default();
        let _ = fs::remove_file(bin.join("log"));
        text
    };
    let made = |c: &str| c.lines().filter(|l| *l == "create dev").count();

    let later = w.new_stew(&["--backlog"]);
    w.ok(&["status"]);
    w.ok(&["repo", "ls"]);
    w.ok(&["export"]);
    for args in [
        &["down", &later][..],
        &["exec", &later, "--", "true"],
        &["enter", &later],
    ] {
        let r = w.stew(args);
        assert_ne!(r.code, 0, "{args:?}");
        assert!(r.stderr.contains("is not placed"), "{args:?}: {}", r.stderr);
    }
    let c = calls();
    assert_eq!(made(&c), 0, "{c}");
    assert!(bin.join("nobox").exists());

    // `new` on the site: the box, then the stew's cell
    let id = w.new_stew(&["--site", "b"]);
    let c = calls();
    let cell =
        format!("cell create dev {id} -e HC_SESSION=stew-{id} -e XDG_RUNTIME_DIR=/var/run/hc");
    assert!(c.contains(&format!("{cell}\ncreate dev\n{cell}\n")), "{c}");
    assert!(
        bin.join("workspace")
            .join(&id)
            .join("notes/stew.yaml")
            .is_file()
    );
    assert_eq!(w.placed()[&id]["site"], "n/b");

    // gone again: `up` of a stew no site lists makes it too; once there, never again
    fs::write(bin.join("nobox"), "").unwrap();
    calls();
    w.ok(&["up", &later, "--site", "b"]);
    assert_eq!(made(&calls()), 1);
    assert_eq!(w.placed()[&later]["site"], "n/b");
    w.ok(&["new", "--site", "b"]);
    assert_eq!(made(&calls()), 0);
}
