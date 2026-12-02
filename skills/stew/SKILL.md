---
name: stew
description: Stews are pieces of work, each with its notes on a git branch, placed in a
  sandbox (box) next to the repos they need. Use to keep this stew's notes and state,
  add a repo, start agents or tabs in it, hand work to a new stew, close it (done and a
  retro), or look at other stews.
---
`stew` here is this system's CLI, not the binary installer of the same name.
You are in a stew: a dir with `notes/` and clones of repos side by side, usually in a cell
of a box shared with other stews, with its own network and docker. Its id is the name of
that dir and of its notes branch, `stew/<id>`.

Notes (`notes/`, a git clone of `stew/<id>`: commit and push it like code, with plain git):
- `notes/stew.yaml` is yours (and Georg's); keep it true, and valid YAML: put `title:` and
  `summary:` in double quotes (a `: ` or ` #` in a bare value breaks the file; the notes
  hook refuses such a commit, and a stew whose `stew.yaml` does not read is listed broken):
  - `title:` a few words; `summary:` one or two sentences on what this stew is for. Set
    both at the start; change them only when the plan shifts, not as the work moves.
  - `state:` `backlog`, `active` or `done`. The work is done when it is finished, merged
    or not (a prototype that answered its question counts): close it as below. Setting it
    back reopens it.
  - `needs: [<id>, …]`: the stews this one waits for. `stew status` marks it blocked until
    each of them is done; nothing else follows from it.
  - `from:` the stew it was made from (stew writes it; leave it).
- `notes/LOG.md`: append `- <YYYY-MM-DD> <what happened>`, one line, at a milestone (a
  decision, a result, a merge, a hand-over), not per step or commit. Its last line is what `stew status` shows of this
  stew's progress, so say plainly there when it needs a human.
- `notes/stew.lock` is stew's: every notes commit records which branch and commit each
  repo here has checked out (a hook does it). Don't edit it; commit `notes/` often.
- `notes/BRIEF.md`, when there is one: what this stew was started with.
- Anything worth keeping goes in `notes/` too, committed: plans, findings, reports, and the
  source of pages you build or publish (with the link in `LOG.md`). Scratchpads and /tmp
  are lost with the session or a reboot, and nothing there is exported.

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

Agents in this stew: start them with hc (`hc --skill` has the commands), never with your
own sub-agent tool, `&` or nohup, and always with their working dir in this stew (`--cwd`
the root or a dir below it, never a scratchpad or /tmp: a session is filed, exported and
kept by where it started). There is no herdr-app here: a tab is an hc label.
- A worker (a sub-task, yours to wait for): `hc run --bg --name <n> --cwd <dir> <agent>
  "<task>; report with hc send $HC_TERMINAL_ID"`. It ends when you end; leave it unlabelled.
- A sibling (work that goes on beside you and after you): `hc run --bg --no-parent --name
  <n> --cwd <dir> …` (or `--parent <t>` to hang it under another terminal), and the labels
  below when Georg should see it. Not `--outlive-parent`: that keeps a child running after
  its parent ends, still your child (in `hc wait --children`, its notes typed into you).
- A tab for Georg (an agent, a server, a shell he will look at): `--label herdr.space=stew
  --label herdr.tab=<id>` on `hc run` (or `hc label <t> …` later); it shows as a tab of
  this stew in herdr-app. Unlabelled terminals stay hidden. `herdr.tab` is the tab's id,
  not its name: herdr-app calls a new tab by its place (1, 2, …) until it is named, on the
  host (`herdr-app do tab.rename '{"id":"<stew id>/<tab id>","name":"<name>"}'`).
- Long builds and tests run in hc too, so you stay reachable (`hc wait`).

Closing (the work is done, or Georg says to close it):
1. Everything committed and pushed (`stew push <id>`); helpers you started killed and removed.
2. What is worth keeping is in `notes/` (above).
3. `notes/RETRO.md`, five to ten lines, from the notes (`LOG.md`, `stew.yaml`, the files in
   `notes/`, `git log`), not the transcripts: what came of it and where to look; what is
   left open; what went wrong or took long; what the tools, the harness or the workflow
   (stew, hc, skills, `AGENTS.md`, how work was split) should learn from it, each as a
   concrete change.
4. `state: done` in `stew.yaml`, and a last `LOG.md` line: done, what came of it, and
   `RETRO.md`. Commit and push `notes/`. `stew down` (Georg's, on the host) takes it off.

Ports: a server in this stew listening on `127.0.0.1` (or on all addresses) is reachable
at `http://<port>.<id>.stew:<proxy port>/`, the same URL from the host and from inside the
box; `stew status <id>` lists the ports something listens on now, with their URLs.
Nothing to restart.
