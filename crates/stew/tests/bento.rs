//! A bento site against a stand-in bento whose cells are dirs: `new` makes a cell and
//! clones in it, status asks the site once, a box's `new` lands on its own site, `down` checks as in a box (no local path
//! survives) and removes the cell, a stopped box's cells are still placed (`down`), the
//! export runs outside every cell and never boots the box.

mod common;

use std::fs;

use common::{World, script};

/// `bento` as stew's driver uses it, cells as dirs in `<its dir>/workspace`: `cell create`,
/// `rm`, `ls` (every dir, `up`, or `down` while the file `stopped` is there), `ports` (none),
/// `start`, and `exec` (in the cell's dir, or the workspace; `-w` mapped; a stopped box with
/// `--no-start` is 122, without it booted), each call logged.
const BENTO: &str = r#"#!/bin/sh
d=$(cd "$(dirname "$0")" && pwd)
printf '%s\n' "$*" >>"$d/log"
ws=$d/workspace
mkdir -p "$ws"
state=up
[ -f "$d/stopped" ] && state=down
case $1 in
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
    assert_eq!(w.placed()[&id]["site"], "b");
    calls();

    // status: one `cell ls` for the site
    let v: serde_json::Value = serde_json::from_str(&w.ok(&["status", "--json"]).stdout).unwrap();
    assert_eq!(v["stews"][0]["live"], "up");
    assert_eq!(calls().matches("cell ls").count(), 1);

    // from inside the box, on the boxes' socket: `new` places on the box's own site
    let r = w.stew_box(&["new", "--title", "sub"], &cell);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let sub = r.stdout.trim().to_string();
    assert_eq!(w.placed()[&sub]["site"], "b");
    assert_eq!(
        w.file(&sub, "stew.yaml").unwrap(),
        format!("state: active\ntitle: 'sub'\nfrom: {id}\n")
    );
    assert_eq!(w.stew_box(&["down", "--force", &sub], &cell).code, 2);
    w.ok(&["down", "--force", &sub]);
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
