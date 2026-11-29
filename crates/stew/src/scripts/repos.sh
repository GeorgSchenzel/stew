# stew's repo state of a placed stew, for status: run in its root through the driver's exec.
# Local only: no fetch, no lock taken, nothing written.
#   sh -c "$script" stew
# A line per clone beside notes/ (as lock.sh finds them), then notes/ as `notes`, its fields
# separated by tabs:
#   C <name> <branch> <detached> <changed> <ahead> <upstream> <remote>
# then DONE. branch: the branch checked out, or the short commit when detached (1, else 0);
# changed: changed or untracked files (1, else 0); ahead: commits of HEAD not on its
# upstream's tracking ref, or with no upstream (or one whose ref is gone, or detached) not on
# any remote ref; upstream: `origin/main`, or empty; remote: the URL of its upstream's remote,
# else origin's, else its only one's, or empty.
set -u
nl='
'
tab=$(printf '\t')
# git takes these from the environment over the repo it is in
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
# never a repo above the stew's root, never an index refreshed on disk
GIT_CEILING_DIRECTORIES=$(pwd -P) || exit 1
export GIT_OPTIONAL_LOCKS=0 GIT_CEILING_DIRECTORIES LC_ALL=C
g() { git -C "$d" -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@" 2>/dev/null; }

one() {
	d=./$1
	detached=0
	br=$(g symbolic-ref -q --short HEAD) || {
		detached=1
		br=$(g rev-parse -q --short HEAD) || br=""
	}
	head=$(g rev-parse -q --verify HEAD) || head=""
	up=""
	[ $detached = 0 ] && { up=$(g rev-parse -q --abbrev-ref --symbolic-full-name '@{u}') || up=""; }
	ahead=0
	if [ -n "$head" ] && [ -n "$up" ]; then
		ahead=$(g rev-list --count '@{u}..HEAD') || ahead=0
	elif [ -n "$head" ]; then
		ahead=$(g rev-list --count HEAD --not --remotes) || ahead=0
	fi
	# a status that fails counts as changed
	changed=1
	st=$(g status --porcelain) && [ -z "$st" ] && changed=0
	rem=""
	[ $detached = 0 ] && { rem=$(g config --get "branch.$br.remote") || rem=""; }
	if [ -z "$rem" ] || [ "$rem" = . ]; then
		if g config --get remote.origin.url >/dev/null; then
			rem=origin
		else
			rem=$(g remote) || rem=""
			case $rem in *"$nl"*) rem="" ;; esac
		fi
	fi
	url=""
	[ -n "$rem" ] && { url=$(g config --get "remote.$rem.url") || url=""; }
	case $url in *"$tab"* | *"$nl"*) url="" ;; esac
	printf 'C\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$1" "$br" "$detached" "$changed" "$ahead" "$up" "$url"
}

for name in *; do
	[ "$name" != notes ] && [ -d "$name" ] && [ ! -L "$name" ] && [ -e "$name/.git" ] || continue
	case $name in *"$nl"* | *"$tab"*) continue ;; esac
	one "$name"
done
[ -e notes/.git ] && one notes
echo DONE
