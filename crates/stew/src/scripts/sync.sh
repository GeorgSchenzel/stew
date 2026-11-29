# stew push and stew pull: each clone beside notes/, then notes/, on the branch it is on,
# never forced. Run in a placed stew's root through the driver's exec:
#   sh -c "$script" stew push   the branch to its upstream; one without: to origin (else the
#                               only remote) under its own name, its upstream set
#   sh -c "$script" stew pull   its upstream's remote fetched, then fast-forward only
# A line per repo, `O <name>: <what>` (done, or nothing to do), `S <name>: <what>` (skipped,
# or left as it is) or `F <name>: <what>` (rejected, failed), then DONE. A detached HEAD is
# skipped. Changed files are left alone: push names them, pull fast-forwards only when git
# does it without touching them (`merge --ff-only`). No hook runs.
set -u
nl='
'
# git takes these from the environment over the repo it is in
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE GIT_CEILING_DIRECTORIES
# never a repo above the stew's root
GIT_CEILING_DIRECTORIES=$(pwd -P) || exit 1
export GIT_TERMINAL_PROMPT=0 GIT_CEILING_DIRECTORIES LC_ALL=C
# never a prompt, never a connection that hangs
export GIT_SSH_COMMAND="${GIT_SSH_COMMAND:-ssh} -o BatchMode=yes -o ConnectTimeout=30 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
export GIT_HTTP_LOW_SPEED_LIMIT=1000 GIT_HTTP_LOW_SPEED_TIME=60
g() { git -C "$d" -c core.hooksPath=/dev/null -c core.fsmonitor=false "$@"; }

say() { printf '%s %s: %s\n' "$1" "$name" "$2"; }
# git's last line of $1, on one line
last() { printf '%s\n' "$1" | sed -n '/./h; ${x;s/^error: //;s/^fatal: //;p;}'; }

# `; not committed: a, b (+3 more)`, or nothing
uncommitted() {
	st=$(g status --porcelain 2>/dev/null) || {
		printf '; its files: git status failed'
		return
	}
	[ -n "$st" ] || return 0
	n=$(printf '%s\n' "$st" | wc -l)
	files=$(printf '%s\n' "$st" | cut -c4- | head -n 3 | awk 'NR > 1 { printf ", " } { printf "%s", $0 }')
	printf '; not committed: %s' "$files"
	[ "$n" -gt 3 ] && printf ' (+%s more)' "$((n - 3))"
	return 0
}

# the branch (none: skipped with S), its upstream's remote and ref (empty: none)
current() {
	br=$(g symbolic-ref -q --short HEAD 2>/dev/null) || {
		say S "skipped: detached HEAD at $(g rev-parse -q --short HEAD 2>/dev/null)"
		return 1
	}
	g rev-parse -q --verify HEAD >/dev/null 2>&1 || {
		say S "skipped: no commit yet"
		return 1
	}
	rem=$(g config --get "branch.$br.remote" 2>/dev/null) || rem=""
	merge=$(g config --get "branch.$br.merge" 2>/dev/null) || merge=""
	[ -n "$merge" ] || rem=""
	[ "$rem" = . ] && rem="" merge=""
	return 0
}

push() {
	current || return 0
	files=$(uncommitted)
	if [ -n "$rem" ]; then
		if g rev-parse -q --verify '@{u}' >/dev/null 2>&1 &&
			[ "$(g rev-list --count '@{u}..HEAD' 2>/dev/null)" = 0 ]; then
			say O "nothing to push$files"
			return
		fi
		set -- "$rem" "refs/heads/$br:$merge"
		done="pushed"
	else
		if g config --get remote.origin.url >/dev/null 2>&1; then
			rem=origin
		else
			rem=$(g remote 2>/dev/null) || rem=""
			case $rem in *"$nl"*) rem="" ;; esac
		fi
		[ -n "$rem" ] || {
			say S "skipped: no remote$files"
			return
		}
		set -- -u "$rem" "refs/heads/$br:refs/heads/$br"
		done="pushed (new on $rem, its upstream)"
	fi
	if out=$(g push --porcelain "$@" 2>&1); then
		say O "$done$files"
		return
	fi
	# `!	<from>:<to>	[rejected] (fetch first)`
	why=$(printf '%s\n' "$out" | sed -n 's/^!	[^	]*	//p' | head -n 1 | sed 's/^\[[^]]*\] *//; s/^(\(.*\))$/\1/')
	if [ -n "$why" ]; then
		say F "rejected: $why$files"
	else
		say F "failed: $(last "$out")$files"
	fi
}

pull() {
	current || return 0
	[ -n "$rem" ] || {
		say S "skipped: no upstream"
		return
	}
	out=$(g fetch -q "$rem" 2>&1) || {
		say F "failed: fetch: $(last "$out")"
		return
	}
	up=$(g rev-parse -q --verify '@{u}' 2>/dev/null) || {
		say S "left: ${merge#refs/heads/} is not on $rem"
		return
	}
	if g merge-base --is-ancestor "$up" HEAD 2>/dev/null; then
		say O "up to date"
	elif g merge-base --is-ancestor HEAD "$up" 2>/dev/null; then
		n=$(g rev-list --count "HEAD..$up")
		if out=$(g merge -q --ff-only "$up" 2>&1); then
			say O "fast-forwarded ($n commits)"
		else
			say S "left: not fast-forwarded: $(printf '%s\n' "$out" | sed -n '1{s/^error: //;s/^fatal: //;p;}')"
		fi
	else
		say S "left: diverged ($(g rev-list --count "$up..HEAD") ahead, $(g rev-list --count "HEAD..$up") behind)"
	fi
}

case ${1:-} in push | pull) ;; *) exit 2 ;; esac
for name in *; do
	[ "$name" != notes ] && [ -d "$name" ] && [ ! -L "$name" ] && [ -e "$name/.git" ] || continue
	case $name in *"$nl"*) continue ;; esac
	d=./$name
	"$1"
done
if [ -e notes/.git ]; then
	name=notes d=./notes
	"$1"
fi
echo DONE
