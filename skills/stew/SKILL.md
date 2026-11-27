---
name: stew
description: Stews are workspaces of repo clones in a sandbox. Use to list or start stews,
  hand work to a new stew, read another stew's notes, or add a repo.
---
`stew` here is this system's CLI, not the binary installer of the same name.
You are in a stew: a dir of writable repo clones plus `notes/`, usually in a cell of a
sandbox (box) shared with other stews, with its own network and docker; `stew info` says
which.

- `notes/` is this stew's own record (plans, findings, anything worth keeping). It is a
  git checkout: commit and push it like code. Its `stew.yaml` belongs to stew; leave it.
- Repos: plain git. Branch, commit, push as the work needs; pushing is how work leaves the box.
- `stew info`: this stew, with its URLs. `stew repos`: repos you can clone in (`git clone
  <url>`).
- Ports: a server in this stew listening on `127.0.0.1` (or on all addresses) is reachable
  at `http://<port>.<short id>.stew:<proxy port>/`, the same URL from the host and from
  inside the box; name a port in a repo's `bento.yaml` (`ports: {web: 8080}`) to use
  `http://web.<short id>.stew:<proxy port>/`. Nothing to restart; `stew info` lists the
  named ones.
- `stew new <repos…> --title <t> [--branch[=name]] [--base b] [--brief f [--start]]
  [--agent a] [--model m]`: a new stew started from this one; prints its id. With
  `--brief`, the file becomes its `notes/BRIEF.md`; with `--start`, an agent begins on it.
  Without `--start` it waits for a human.
- Agents in this stew: hc, see `hc --skill`. Agents in a new stew: `stew new`.
- To show a terminal to Georg as a tab of this stew's space in herdr-app, start it with
  `hc run --bg --label herdr.space=stew --label herdr.tab=<name> …` (or add the labels later
  with `hc label <t> …`). Unlabelled terminals stay hidden; leave background workers that way.
- `stew agent <id> "<task>"`: an agent in another stew you started (e.g. a prepared one).
- `stew ls --from .`: stews started from here, with their state and agents' status
  (`--json`: with their READMEs, as last pushed).
- Another stew's notes: `git fetch origin stew/<id>:refs/remotes/origin/stew/<id>`,
  then `git show origin/stew/<id>:<path>`. Links look like `<id>:<path>`, `<repo>@<branch>`.
- `notes/README.md`: a short paragraph telling someone new what this stew is and why it
  exists, then `## Now`, where things stand. Keep it true and push it: it is what people
  (and `stew ls`) see of this stew. Say plainly in Now when it needs a human.
- `notes/LOG.md`: append `- <date> <what happened>` when something worth remembering
  happens; high-level, not per commit.

This stew's record (stew writes `stew.yaml`; you use these):
- `stew link <url>`: when something of this stew lives elsewhere (a PR, a doc, a
  dashboard), so it can be found from here.
- `stew needs <id>`: when this stew should be done after another one.
- `stew done --note "…"`: when the work is finished, merged or not (a prototype that
  answered its question counts). Push everything first, repos and `notes/`; the note
  says what came of it and where to look. It refuses with unpushed work (and says
  what), and while stews started from this one are not done. A human reopens it.
- `stew status [--json]`: every stew by group (done, in progress, ready, waiting),
  with its agents and its last notes commit.

Inbox (messages between stews; files in `inbox/` of a stew's notes, never deleted):
- `stew send <id> "text"` (or `-f file`, `-` for stdin): a message into another stew's
  inbox, e.g. news that changes its work. To answer, send one back with `--re <ref>`
  (`<short id>/<name>`, as `stew inbox` shows it).
- `stew inbox`: this stew's unseen messages; `stew inbox <ref>` shows one in full and
  marks it seen. Nothing announces a message: look when told to read the inbox, and
  when a push of `notes/` was rejected (pull, then `stew inbox`).
