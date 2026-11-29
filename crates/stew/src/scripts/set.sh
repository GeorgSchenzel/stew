# stew set in a placed stew: its stew.yaml committed in notes/ and pushed from there, so the
# clone and the remote never part. Run in the stew's root through the driver's exec:
#   sh -c "$script" stew read <id>                      notes/' HEAD commit on a line, then its stew.yaml
#   sh -c "$script" stew write <id> <commit> <message>  stdin as stew.yaml, committed alone on <commit>, pushed
# The push carries that commit alone: when notes/ was ahead of its remote branch already, the
# commit stays local and a `W <message>` line says so. A refusal is `R <why>` on stdout and
# exit 3: notes/ not on stew/<id>, its stew.yaml changed (staged or not), HEAD moved since
# `read`, a push that does not go (the commit is taken back: notes/ is as it was). No hook
# runs, no other file is touched, nothing is forced.
set -u
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
export GIT_TERMINAL_PROMPT=0
# git never finds a repo above the stew's root
GIT_CEILING_DIRECTORIES=$(pwd -P) || exit 1
export GIT_CEILING_DIRECTORIES
g() { git -C notes -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
no() {
	printf 'R %s\n' "$*"
	exit 3
}
id=$2
[ "$(g symbolic-ref -q HEAD)" = "refs/heads/stew/$id" ] || no "notes/ is not on its branch stew/$id"
changed=$(g status --porcelain -- stew.yaml) || exit 1
[ -z "$changed" ] || no "notes/stew.yaml has changes that are not committed (commit them, or set the state there)"
head=$(g rev-parse -q --verify HEAD) || exit 1

case $1 in
read)
	printf '%s\n' "$head"
	g show "$head:stew.yaml"
	;;
write)
	old=$3
	[ "$head" = "$old" ] || no "notes/ has a new commit since its stew.yaml was read (try again)"
	back() { g checkout -q "$old" -- stew.yaml; }
	# its commits not on the remote branch (that ref gone: not on any remote ref)
	if g rev-parse -q --verify "refs/remotes/origin/stew/$id" >/dev/null; then
		ahead=$(g rev-list --count "refs/remotes/origin/stew/$id..HEAD") || exit 1
	else
		ahead=$(g rev-list --count HEAD --not --remotes) || exit 1
	fi
	cat >notes/stew.yaml || {
		back
		exit 1
	}
	g commit -q --only -m "$4" -- stew.yaml || {
		back
		exit 1
	}
	new=$(g rev-parse HEAD) || exit 1
	if [ "$ahead" -gt 0 ]; then
		printf 'W committed in notes/, not pushed: notes/ is %s commits ahead (stew push %s)\n' "$((ahead + 1))" "$id"
	elif ! err=$(g push -q origin "HEAD:refs/heads/stew/$id" 2>&1); then
		g update-ref HEAD "$old" "$new" && back
		no "notes/ could not push its commit, which is taken back ($(printf '%s' "$err" | tail -n 2 | tr '\n' ' '))"
	fi
	;;
esac
