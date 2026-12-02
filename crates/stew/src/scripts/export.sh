# Sessions export, run on a site in the dir that holds its stews (the base: `/workspace` in
# a box), outside every stew, through the driver's exec_site, with each agent's own tools:
#   sh -c "$script" stew list <scope> [<projects dir>]  what there is, then DONE
#   sh -c "$script" stew send <wanted  the wanted sessions' contents, then DONE
# scope: `all` (every session in this HOME: a box), `base` (claude's sessions that ran in
# the base or below: a host site, whose HOME has more than stews) or `claude` (every claude
# session of <projects dir>, nothing of opencode: the hub's host pass). Claude's sessions are
# read from <projects dir>, else `${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects`; links below
# it are never followed.
# list prints
#   R <base>                                     the base (physical path)
#   C <file> <sha256> <cwd>                      a claude session jsonl, or a sub-agent's
#                                                (<project>/<session>/subagents/*.jsonl),
#                                                and its first cwd (a sub-agent's: else its
#                                                session's)
#   V opencode <version>
#   O <dir> <n> + n bytes + newline              `opencode session list --format json` run
#                                                in <dir> (relative to the base): the base,
#                                                each stew's root, and one clone of each
#                                                repo (a list names its project's sessions)
#   E <dir> <message>                            something that could not be listed, and
#                                                the dir it concerns (empty: none)
# send reads `C <file> <from>` and `O <dir> <session>` lines and prints for each
#   F C <file> <from> <n> + n bytes + newline    the file as it is now from byte <from>
#                                                (claude only appends), or from 0 when
#                                                it is shorter or <from> is not a line's
#                                                end; read in place, never copied
#   F M <file> <n> + n bytes + newline           a sub-agent's: claude's own
#                                                `<agent>.meta.json` beside it, if there
#   F O <session> <n> + n bytes + newline        `opencode session export <session>`
#   N <file or session> <message>                what could not be sent
# Fields are tab-separated. Nothing is written in the base: temporary files go to mktemp.
# Tool outputs (`<session>/tool-results/`) are never read.
set -u
export GIT_TERMINAL_PROMPT=0
tab=$(printf '\t')
nl='
'
base=$(pwd -P)
# git never finds a repo above the base
export GIT_CEILING_DIRECTORIES=$base
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT

# a record: the header fields, the byte count, the bytes, a newline
emit() {
	n=$(wc -c <"$2" | tr -d ' ')
	printf '%s\t%s\n' "$1" "$n"
	cat "$2"
	printf '\n'
}

# sha256 of stdin, "<hex>  -": coreutils' sha256sum, or shasum on macOS, which has none
sha256() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum
	else
		shasum -a 256
	fi
}

# pad <projects dir> <cwd>: a session that ran in claude's scratchpad of another session
# (`…/claude-<uid>/<its project dir>/<its session>/scratchpad…`: a worker it started there)
# counts as run where that session ran, so it is filed under that session's stew; else the
# cwd as it is. The project dir names that session exactly, where the encoded dir alone
# would be lossy.
padkey() {
	printf '%s\n' "$1" | sed -n 's#^.*/claude-[^/]*/\([^/][^/]*\)/\([0-9a-f][0-9a-f-]*\)/scratchpad\(/.*\)\{0,1\}$#\1/\2#p'
}
pad() {
	k=$(padkey "$2")
	if [ -n "$k" ] && [ -f "$1/$k.jsonl" ] && [ ! -L "$1/$k.jsonl" ]; then
		up=$(grep -m1 -o '"cwd":"[^"]*"' "$1/$k.jsonl" | sed 's/^"cwd":"//; s/"$//')
		# one level only: a scratchpad's scratchpad stays where it ran
		if [ -n "$up" ] && [ -z "$(padkey "$up")" ]; then
			printf '%s\n' "$up"
			return
		fi
	fi
	printf '%s\n' "$2"
}

# owner <the rest of a project dir's name after the base's>: the stew dir below the base it
# names (the longest that is there: the encoding is lossy), else "" (whose it is can't be
# told: every stew's problem)
owner() {
	rest=$1
	while [ -n "$rest" ]; do
		[ -d "$base/$rest" ] && [ ! -L "$base/$rest" ] && {
			printf '%s\n' "$base/$rest"
			return
		}
		case $rest in *-*) rest=${rest%-*} ;; *) rest="" ;; esac
	done
}

oneline() {
	printf '%s' "$*" | tr '\t\n' '  '
}

# err <dir it concerns, or ""> <message…>
err() {
	d=$1
	shift
	printf 'E\t%s\t%s\n' "$(oneline "$d")" "$(oneline "$*")"
}

# opencode in its own private server (--standalone): no background service is left behind
oc() {
	opencode "$@" --standalone
}

case ${1:-} in
list)
	scope=${2:-base}
	printf 'R\t%s\n' "$base"
	# claude: ~/.claude/projects/<the dir, every non-alphanumeric a dash>/<session>.jsonl
	cdir=${3:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects}
	enc=$(printf '%s' "$base" | sed 's/[^A-Za-z0-9]/-/g')
	if [ -d "$cdir" ]; then
		for d in "$cdir"/*; do
			[ -d "$d" ] && [ ! -L "$d" ] || continue
			if [ "$scope" = base ]; then
				case ${d##*/} in
				"$enc" | "$enc"-* | *-"$enc"-*) ;; # the last: scratchpads (see pad)
				*) continue ;;
				esac
			fi
			for f in "$d"/*.jsonl "$d"/*/subagents/*.jsonl; do
				[ -f "$f" ] && [ ! -L "$f" ] || continue
				case $f in *"$tab"* | *"$nl"*) continue ;; esac
				# no link below projects/ is followed: a session dir or subagents/ either
				case $f in */subagents/*)
					[ ! -L "${f%/subagents/*}" ] && [ ! -L "${f%/*}" ] || continue
					;;
				esac
				# the encoding is lossy (dir-a and dir/a look the same): the cwd decides
				cwd=$(grep -m1 -o '"cwd":"[^"]*"' "$f" | sed 's/^"cwd":"//; s/"$//')
				case $f in */subagents/*)
					[ -n "$cwd" ] || cwd=$(grep -m1 -o '"cwd":"[^"]*"' "${f%/subagents/*}.jsonl" 2>/dev/null | sed 's/^"cwd":"//; s/"$//')
					;;
				esac
				cwd=$(pad "$cdir" "$cwd")
				if [ "$scope" = base ]; then
					case $cwd in "$base" | "$base"/*) ;; *)
						# its project dir names a dir below the base, but it did not run
						# there: a session of a stew that would be missed, said out loud
						case ${d##*/} in *-"$enc"-*)
							err "$(owner "${d##*"$enc"-}")" "not exported: $f ran outside its stew (in $cwd); start agents in the stew"
							;;
						esac
						continue
						;;
					esac
				fi
				sum=$(sha256 <"$f") || {
					err "$cwd" "cannot read $f"
					continue
				}
				printf 'C\t%s\t%s\t%s\n' "$f" "${sum%% *}" "$cwd"
			done
		done
	fi
	if [ "$scope" != claude ] && command -v opencode >/dev/null 2>&1; then
		v=$(opencode --version 2>/dev/null | head -n 1)
		printf 'V\topencode\t%s\n' "$v"
		# the base and each stew's root (no repo: one project), and in each stew a clone per
		# repo (its first commit names its project): each stew's sessions listed from its
		# own dirs, so a failure is that stew's
		dirs=.
		for r in */; do
			seen=""
			r=${r%/}
			[ -d "$r" ] && [ ! -L "$r" ] || continue
			case $r in *"$tab"* | *"$nl"*) continue ;; esac
			dirs="$dirs$nl$r"
			for c in "$r"/*/; do
				c=${c%/}
				[ -d "$c" ] && [ ! -L "$c" ] && [ -e "$c/.git" ] || continue
				case $c in *"$tab"* | *"$nl"*) continue ;; esac
				first=$(git -C "$c" rev-list --max-parents=0 HEAD 2>/dev/null | tail -n 1)
				if [ -n "$first" ]; then
					case $seen$nl in *"$nl$first$nl"*) continue ;; esac
					seen="$seen$nl$first"
				fi
				dirs="$dirs$nl$c"
			done
		done
		printf '%s\n' "$dirs" | while IFS= read -r d; do
			if (cd "$d" && oc session list --format json -n 1000000) >"$tmp/l" 2>"$tmp/e"; then
				emit "O$tab$d" "$tmp/l"
			else
				err "$base/$d" "opencode session list in $d failed: $(tail -n 3 "$tmp/e")"
			fi
		done
	fi
	;;
send)
	while IFS=$tab read -r kind a b; do
		case $kind in
		C)
			# read in place, from <from>: claude only appends, and appends while it is read
			if [ -f "$a" ] && [ ! -L "$a" ] && [ -r "$a" ] && len=$(wc -c <"$a" 2>"$tmp/e"); then
				len=$(printf '%s' "$len" | tr -d ' ')
				from=${b:-0}
				case $from in '' | *[!0-9]*) from=0 ;; esac
				# the byte before <from> ends a line, else all of it
				if [ "$from" -gt 0 ] && { [ "$len" -lt "$from" ] ||
					[ "$(tail -c +"$from" "$a" | head -c 1 | od -An -c | tr -d ' ')" != '\n' ]; }; then
					from=0
				fi
				n=$((len - from))
				printf 'F\tC\t%s\t%s\t%s\n' "$a" "$from" "$n"
				# exactly n bytes, a file cut shorter meanwhile padded with NULs (no line ends:
				# not stored)
				if [ "$n" -gt 0 ]; then
					{
						tail -c +"$((from + 1))" "$a" 2>/dev/null | head -c "$n"
						head -c "$n" /dev/zero
					} | head -c "$n"
				fi
				printf '\n'
				case $a in */subagents/*.jsonl)
					m=${a%.jsonl}.meta.json
					if [ -f "$m" ] && [ ! -L "$m" ] && cp "$m" "$tmp/m" 2>/dev/null; then
						emit "F${tab}M$tab$a" "$tmp/m"
					fi
					;;
				esac
			else
				printf 'N\t%s\t%s\n' "$a" "cannot read it: $(oneline "$(tail -n 3 "$tmp/e" 2>/dev/null)")"
			fi
			;;
		O)
			if (cd "$a" && oc session export "$b") >"$tmp/x" 2>"$tmp/e"; then
				emit "F${tab}O$tab$b" "$tmp/x"
			else
				printf 'N\t%s\t%s\n' "$b" "opencode session export in $a failed: $(oneline "$(tail -n 3 "$tmp/e")")"
			fi
			;;
		*) err "" "bad request line: $kind" ;;
		esac
	done
	;;
*)
	err "" "usage: list <all|base> | send"
	exit 2
	;;
esac
printf 'DONE\n'
