# stew's clones, run in a stew's root through the driver's exec when it is placed:
#   sh -c "$script" stew <notes remote> <id> <hook> [<dir> <remote> <branch> <commit>]...
# notes/ is a single-branch clone of stew/<id> with stew's pre-commit hook (<hook>: the lock
# script) in its own git dir, set in its own config (core.hooksPath), never in its tree.
# Each repo is cloned on <branch> (empty: the remote's default), and with no branch its
# HEAD is detached at <commit> when there is one. What is there already (a place that was
# made but never recorded) is left as it is; the hook is set again. Warnings are
# `W <message>` lines.
set -eu
# git takes these from the environment over the repo it is in
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
export GIT_TERMINAL_PROMPT=0
g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
notes=$1
id=$2
hook=$3
shift 3
[ -e notes ] || g clone -q --single-branch --branch "stew/$id" -- "$notes" notes
hooks=$(g -C notes rev-parse --absolute-git-dir)/stew-hooks
mkdir -p "$hooks"
printf '%s' "$hook" >"$hooks/pre-commit"
chmod +x "$hooks/pre-commit"
g -C notes config core.hooksPath "$hooks"
while [ $# -ge 4 ]; do
	if [ -e "$1" ]; then
		shift 4
		continue
	fi
	if [ -n "$3" ]; then
		g clone -q --branch "$3" -- "$2" "$1"
	else
		g clone -q -- "$2" "$1"
	fi
	if [ -z "$3" ] && [ -n "$4" ] &&
		! g -C "$1" -c advice.detachedHead=false checkout -q --detach "$4" 2>/dev/null; then
		printf 'W %s: commit %s is not on its remote; left on its default branch\n' "$1" "$4"
	fi
	shift 4
done
