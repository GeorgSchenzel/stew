#!/bin/sh
# stew.lock: stew's pre-commit hook in a stew's notes/ clone (installed in its own git dir
# and config when the stew is placed; agents use plain git), and stew's last lock at `down`:
#   (as the hook, in notes/)          writes stew.lock and adds it to the commit
#   sh -c "$script" stew commit <id>  in the stew's root: the same, committed and pushed,
#                                     and the branch checked to be all on its remote
# stew.lock is a YAML list, one entry per clone beside notes/: its name (the dir), remote
# (origin, else its only one), branch (none when detached) and HEAD commit (none before the
# first one), as they are, uncommitted work or not; every value in single quotes.
set -u
nl='
'
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/''/g")"; }

# the lock of the clones in .., on stdout
lock() (
	# git in the clones: none of the hook's own repo variables
	unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_PREFIX
	export GIT_OPTIONAL_LOCKS=0
	g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
	n=0
	for d in ../*; do
		name=${d#../}
		[ "$name" != notes ] && [ -d "$d" ] && [ ! -L "$d" ] && [ -e "$d/.git" ] || continue
		case $name in *"$nl"*) continue ;; esac
		url=$(g -C "$d" remote get-url origin 2>/dev/null) || {
			rems=$(g -C "$d" remote 2>/dev/null) || rems=""
			case $rems in
			"" | *"$nl"*) url="" ;;
			*) url=$(g -C "$d" remote get-url "$rems" 2>/dev/null) || url="" ;;
			esac
		}
		br=$(g -C "$d" symbolic-ref -q --short HEAD 2>/dev/null) || br=""
		head=$(g -C "$d" rev-parse -q --verify HEAD 2>/dev/null) || head=""
		printf -- '- name: %s\n' "$(q "$name")"
		[ -n "$url" ] && printf '  remote: %s\n' "$(q "$url")"
		[ -n "$br" ] && printf '  branch: %s\n' "$(q "$br")"
		[ -n "$head" ] && printf '  commit: %s\n' "$(q "$head")"
		n=$((n + 1))
	done
	[ $n -gt 0 ] || printf '[]\n'
)

write() {
	lock >stew.lock.tmp && mv stew.lock.tmp stew.lock
}

if [ "${1:-}" = commit ]; then
	# every step must work, or the script fails (and `down` with it); a rebase that
	# can't be done is aborted, never left in progress
	id=$2
	unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
	export GIT_TERMINAL_PROMPT=0
	g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
	fail() {
		printf 'stew: %s\n' "$*" >&2
		exit 1
	}
	cd notes || fail "no notes/"
	br=$(g symbolic-ref -q --short HEAD) || br=""
	[ "$br" = "stew/$id" ] || fail "notes/ is on ${br:-a detached HEAD}, not stew/$id: switch it back first"
	# only the half of the identity git lacks
	if ! g config user.name >/dev/null; then
		export GIT_AUTHOR_NAME=stew GIT_COMMITTER_NAME=stew
	fi
	if ! g config user.email >/dev/null; then
		export GIT_AUTHOR_EMAIL=stew@localhost GIT_COMMITTER_EMAIL=stew@localhost
	fi
	write || fail "cannot write stew.lock"
	g add -- stew.lock || fail "cannot add stew.lock"
	if ! g diff --cached --quiet -- stew.lock; then
		g commit -q -m "stew: lock" -- stew.lock || fail "cannot commit stew.lock"
	fi
	if ! g push -q origin "HEAD:refs/heads/stew/$id" 2>/dev/null; then
		if ! g pull -q --rebase origin "stew/$id"; then
			g rebase --abort 2>/dev/null
			fail "notes/ does not rebase onto what its remote has now: nothing pushed"
		fi
		g push -q origin "HEAD:refs/heads/stew/$id" || fail "cannot push notes/"
	fi
	# and the remote has every commit of the branch now
	g fetch -q origin "refs/heads/stew/$id" || fail "cannot fetch stew/$id back"
	g merge-base --is-ancestor HEAD FETCH_HEAD || fail "notes/ is not all on its remote"
	exit 0
fi

# as the hook. A commit of some paths only (`git commit <paths>`) is made from a temporary
# index the repo's own never learns from: its lock waits for the next whole commit (or
# `down`), else the index would say stew.lock is deleted
case ${GIT_INDEX_FILE:-} in */next-index-*) exit 0 ;; esac
# a lock that can't be written doesn't stop the commit
if write; then
	git add -- stew.lock
else
	rm -f stew.lock.tmp
	echo "stew: stew.lock is not updated" >&2
fi
exit 0
