#!/bin/sh
# stew.lock: stew's pre-commit hook in a stew's notes/ clone (installed in its own git dir
# and config when the stew is placed; agents use plain git), and stew's last lock at `down`:
#   (as the hook, in notes/)          writes stew.lock and adds it to the commit
#   sh -c "$script" stew commit <id>  in the stew's root: the same, committed and pushed,
#                                     and the branch checked to be all on its remote
# stew.lock is a YAML list, one entry per clone beside notes/: its name (the dir), remote
# (origin, else its only one; as configured, before any url.<x>.insteadOf), branch (none
# when detached) and HEAD commit (none before the first one), as they are, uncommitted work
# or not; every value in single quotes.
set -u
nl='
'
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/''/g")"; }

# the lock of the clones in .., on stdout
lock() (
	# git in the clones: none of the hook's own repo variables
	unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_PREFIX
	# never a repo above the stew's root
	GIT_CEILING_DIRECTORIES=$(cd .. && pwd -P) || exit 1
	export GIT_OPTIONAL_LOCKS=0 GIT_CEILING_DIRECTORIES
	g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
	n=0
	for d in ../*; do
		name=${d#../}
		[ "$name" != notes ] && [ -d "$d" ] && [ ! -L "$d" ] && [ -e "$d/.git" ] || continue
		case $name in *"$nl"*) continue ;; esac
		url=$(g -C "$d" config --get remote.origin.url 2>/dev/null) || {
			rems=$(g -C "$d" remote 2>/dev/null) || rems=""
			case $rems in
			"" | *"$nl"*) url="" ;;
			*) url=$(g -C "$d" config --get "remote.$rems.url" 2>/dev/null) || url="" ;;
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
	# every step must work, or the script fails (and `down` with it). notes/ is brought up
	# to its remote first (a fast-forward), so stew's own lock commit goes on top of it and
	# has nothing to conflict with; a lock commit that is not pushed is taken back. Nothing
	# else of notes/ is changed.
	id=$2
	unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
	export GIT_TERMINAL_PROMPT=0
	# never a repo above the stew's root (notes/ not a repo of its own)
	GIT_CEILING_DIRECTORIES=$(pwd -P)
	export GIT_CEILING_DIRECTORIES
	g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
	fail() {
		printf 'stew: %s\n' "$*" >&2
		exit 1
	}
	cd notes || fail "no notes/"
	[ "$(g rev-parse --show-toplevel 2>/dev/null)" = "$GIT_CEILING_DIRECTORIES/notes" ] ||
		fail "notes/ is not a git clone of its own"
	br=$(g symbolic-ref -q --short HEAD) || br=""
	[ "$br" = "stew/$id" ] || fail "notes/ is on ${br:-a detached HEAD}, not stew/$id: switch it back first"
	# only the half of the identity git lacks
	if ! g config user.name >/dev/null; then
		export GIT_AUTHOR_NAME=stew GIT_COMMITTER_NAME=stew
	fi
	if ! g config user.email >/dev/null; then
		export GIT_AUTHOR_EMAIL=stew@localhost GIT_COMMITTER_EMAIL=stew@localhost
	fi
	g fetch -q origin "refs/heads/stew/$id" || fail "cannot fetch stew/$id: nothing changed"
	if ! g merge-base --is-ancestor FETCH_HEAD HEAD; then
		# stew.lock is stew's own: what the hook left of it gives way to the remote's
		# (one the branch never had would stand in the fast-forward's way: removed)
		g reset -q -- stew.lock 2>/dev/null
		g checkout -q -- stew.lock 2>/dev/null || rm -f stew.lock
		g merge -q --ff-only FETCH_HEAD ||
			fail "notes/ has commits its remote lacks, and its remote moved on: nothing changed"
	fi
	write || fail "cannot write stew.lock"
	g add -- stew.lock || fail "cannot add stew.lock"
	committed=0
	if ! g diff --cached --quiet -- stew.lock; then
		g commit -q -m "stew: lock" -- stew.lock || fail "cannot commit stew.lock"
		committed=1
	fi
	if ! g push -q origin "HEAD:refs/heads/stew/$id"; then
		# not pushed: its own commit taken back (the lock stays in the tree, as the hook
		# leaves it)
		[ $committed = 0 ] || g reset -q --soft HEAD~1
		fail "cannot push notes/: no lock committed"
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
