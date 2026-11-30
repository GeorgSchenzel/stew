---
name: stew
description: Stews are pieces of work, each with its notes on a git branch, placed in a
  sandbox (box) next to the repos they need. Use to keep this stew's notes and state,
  add a repo, hand work to a new stew, or look at other stews.
---
`stew` here is this system's CLI, not the binary installer of the same name.
You are in a stew: a dir with `notes/` and clones of repos side by side, usually in a cell
of a box shared with other stews, with its own network and docker. Its id is the name of
that dir and of its notes branch, `stew/<id>`.

Notes (`notes/`, a git clone of `stew/<id>`: commit and push it like code, with plain git):
- `notes/stew.yaml` is yours (and Georg's); keep it true, and valid YAML: put `title:` and
  `summary:` in double quotes (a `: ` or ` #` in a bare value breaks the file; the notes
  hook refuses such a commit, and a stew whose `stew.yaml` does not read is listed broken):
  - `title:` a few words; `summary:` one or two sentences on what this stew is for, changed
    only when its scope changes.
  - `state:` `backlog`, `active` or `done`. Set `state: done` when the work is finished,
    merged or not (a prototype that answered its question counts), with a last line in
    `LOG.md` saying what came of it and where to look. Setting it back reopens it.
  - `needs: [<id>, …]`: the stews this one waits for. `stew status` marks it blocked until
    each of them is done; nothing else follows from it.
  - `from:` the stew it was made from (stew writes it; leave it).
- `notes/LOG.md`: append `- <YYYY-MM-DD> <what happened>` when something worth remembering
  happens; high-level, not per commit. Its last line is what `stew status` shows of this
  stew's progress, so say plainly there when it needs a human.
- `notes/stew.lock` is stew's: every notes commit records which branch and commit each
  repo here has checked out (a hook does it). Don't edit it; commit `notes/` often.
- `notes/BRIEF.md`, when there is one: what this stew was started with.
- Anything else you want to keep (plans, findings) goes in `notes/` too.

Repos: plain git. Branch (any name), commit, push as the work needs; pushing is how work
leaves the box, and the stew is only taken down once everything is pushed.
- `stew repo add <repo>`: clone a repo into this stew, by URL or by the name of one a stew
  has used (`stew repo ls` lists them; `owner/name` when two share a name).
- `stew repo drop <repo>`: take a repo (its dir's name) out of this stew; refused while its
  clone has unpushed work.
- `stew push <id>` / `stew pull <id>` (this stew's id): push, or fetch and fast-forward,
  the branch every repo here and `notes/` is on, a line each (never forced; what it can't
  do is named).
- A repo no stew has used: find it with `gh` (GitHub) or `glab` (GitLab), which have this
  box's token (`gh repo list <owner>`, `gh search repos <words>`, `glab repo list`), then
  `stew repo add <url>`.

Other stews:
- `stew status [--json]`: every stew by state, where it is placed, blocked or not, its
  summary, repos and last log line. `stew status <id>`: one in full, with its log and,
  while its box runs, its URLs.
- Another stew's notes: `git -C notes fetch origin stew/<id>`, then
  `git -C notes show FETCH_HEAD:<path>`.
- `stew new [repos…] --title <t> --brief <file> [--start]`: hand work to a new stew (made
  from this one: its `from:` says so); prints its id. The brief becomes its
  `notes/BRIEF.md`; with `--start` an agent begins on it, else it waits for a human.
  `--backlog` only records it, placed nowhere.
- `stew agent <id> [--agent claude|opencode|antigravity] [--model <m>] [--account <a>]
  "<task>"`: an agent in another placed stew (from a box: one placed in this box).
  `--account` picks the claude account for that agent; on `stew new` it is the account of
  everything in the new stew. Only when the person asked for one (the box-agents skill, if
  present, lists the accounts).
- From a box, `stew` takes only `status`, `repo ls`/`add`/`drop`, `new`, `up` and `agent`,
  on this box's site; `down`, `--force`, `--site`, `exec`, `enter` and `export` are
  Georg's, on the host.

Agents in this stew: start sub-agents and background work with hc (`hc run`, `hc wait`,
`hc read`, `hc send`; see `hc --skill`), never with your own sub-agent tool or `&`. To show
a terminal to Georg as a tab of this stew in herdr-app, start it with
`hc run --bg --label herdr.space=stew --label herdr.tab=<name> …` (or add the labels later
with `hc label <t> …`); unlabelled terminals stay hidden, leave background workers that way.

Ports: a server in this stew listening on `127.0.0.1` (or on all addresses) is reachable
at `http://<port>.<id>.stew:<proxy port>/`, the same URL from the host and from inside the
box; `stew status <id>` lists the ports something listens on now, with their URLs.
Nothing to restart.
