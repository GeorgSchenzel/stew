# stew's clones, run in a stew's new root through the driver's exec when it is placed:
#   sh -c "$script" stew <notes remote> <id> [<dir> <remote> <branch> <commit>]...
# notes/ is a single-branch clone of stew/<id> with stew's pre-commit hook (`stew hook`: the
# lock) in its own git dir, set in its own config (core.hooksPath), never in its tree. Each
# repo is cloned on <branch> (empty: the remote's default), and with no branch its HEAD is
# detached at <commit> when there is one. Warnings are `W <message>` lines.
set -eu
# git takes these from the environment over the repo it is in
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
export GIT_TERMINAL_PROMPT=0
# git never finds a repo above the stew's root (a root inside another work tree)
root=$(pwd -P)
export GIT_CEILING_DIRECTORIES=$root
g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }
notes=$1
id=$2
shift 2
g clone -q --single-branch --branch "stew/$id" -- "$notes" notes
hooks=$(g -C notes rev-parse --absolute-git-dir)/stew-hooks
mkdir -p "$hooks"
printf '#!/bin/sh\nexec stew hook\n' >"$hooks/pre-commit"
chmod +x "$hooks/pre-commit"
g -C notes config core.hooksPath "$hooks"
while [ $# -ge 4 ]; do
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
