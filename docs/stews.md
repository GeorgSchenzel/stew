# Stews: what they are and where their data is

A stew is one piece of work: its notes, and the repos it concerns. This page describes a
stew's data and layout. The commands are in the README.

## A stew is a branch

Every stew is the branch `stew/<id>` of one notes repo (`artifacts:` in
`~/.config/stew/config.yaml`). The branch is the whole stew: stew keeps no other record,
and a stew can be placed anywhere again from its branch alone.

The **id** names the branch, and the stew's dir or cell where it is placed. stew makes two
random words (`brisk-otter`). Any id is valid that is at most 32 characters of `a-z`,
`0-9` and `-`, with no leading, trailing or double dash, and not `t<digits>`. It never
changes.

## The files on the branch

| File | Written by | Holds |
|---|---|---|
| `stew.yaml` | stew at `new` (its `state:` at `set`, `down --done`); then you and agents | the state and what the board shows |
| `LOG.md` | agents (stew writes the first line) | what happened, a line each |
| `stew.lock` | stew only | the repos of the stew |
| `BRIEF.md` | stew, at `new --brief` | what the stew started with |
| anything else | you and agents | notes |

### `stew.yaml`

```yaml
state: active            # required: backlog, active, done or deleted
title: 'Port forwarding'
summary: |
  What this is about, for the board.
needs: [calm-fox]        # ids of stews this one waits for
from: brisk-otter        # the stew it was made from
```

- `state:` is required. A branch whose `stew.yaml` has none, or is no YAML mapping, is a
  warning in `stew status` (in a box, only of its own stew's branch) and is not listed;
  commands on it refuse.
- A stew is **blocked** while a stew in its `needs` is not `done`.
- Unknown keys are ignored, so the file can hold more. stew writes it at `new`; after
  that only its `state:` line, at `stew set <id> state=…` and `stew down <id> --done`
  (that line alone: every other byte stays). Otherwise the state is changed by editing the file
  and committing.
- A **deleted** stew is only hidden: it is on no board and in no warning, `stew status
  <id>` still shows it, and its branch stays. `stew set <id> state=backlog` brings it back.
  A placed stew is taken down before it is deleted; `stew up` refuses a deleted one.

### `LOG.md`

Lines of the form `- <date> <what happened>`. stew writes the first (`- 2026-11-28
created`, or `created from <id>`); the board shows the last.

### `stew.lock`

The stew's repos, as they were at the last notes commit. A YAML list, every value
single-quoted:

```yaml
- name: 'app'
  remote: 'https://github.com/owner/app'
  branch: 'feature/x'
  commit: '5f3c…'
```

- `name` is the clone's dir name. `branch` is missing when HEAD was detached. `branch`
  and `commit` are missing in the first lock of a stew made with repos, until its first
  notes commit.
- `stew up` clones from it: each repo on its `branch` (the branch's head wins over the
  locked commit; a branch gone from its remote gives the default branch and a warning), or
  detached at `commit` when there is no branch.
- It is written by a pre-commit hook in a placed stew's `notes/` clone, so every notes
  commit records the clones beside it; a clone made by hand is recorded like one stew
  made. At `down`, after the pushed check, the hub writes it once more on the branch.

## Order and dates

The board groups stews by `state` (`active`, `backlog`, `done`, then any other by name)
and orders each group by the committer date of the branch's last commit, the most recent
first.

## Placed or not

A stew is **placed** when a site has a place of its id; otherwise it is only its branch.
The hub keeps no record of this: it asks the sites each time.

A site is a way of placing stews: a driver and its settings, named in `sites:` in the
config (`<node>/<site>` is its full name, on the board). There is none unless the config names
one.

| Driver | A stew's place | Isolation |
|---|---|---|
| `bento` | a cell of one box (`box:`, made by the first stew placed there), `/workspace/<id>` in it | the VM; its own network namespace and docker |
| `host` | a dir, `<root>/<id>` (default root `~/projects/stews`) | none |

A place looks the same on both:

```
<id>/
  notes/        a single-branch clone of stew/<id>, with the lock hook
  app/          a clone of each repo in the lock, named as in the lock
  lib/
```

- `notes/` is an ordinary clone: commit and push notes with plain git. The hook is in its
  own git dir (`.git/stew-hooks`, set by `core.hooksPath` in that clone's config), never in
  the tree.
- The clones are ordinary clones on their own remotes. Nothing of stew is in them, so
  colleagues see only branches and commits.
- A process in a place finds its stew from `notes/` (its branch) and the hub from
  `STEW_HUB`. Each placed stew has its own herdr core (`HC_SESSION=stew-<id>`).

`stew down` takes a stew off its site. It refuses while anything in the place is not on a
remote (commits, stashes, untracked or changed files, in `notes/` and every clone), and it
writes the last lock first; `--done` closes it, its state done in that commit. The branch
stays; `stew up` places it again, with the state it finds.

## The other data

| What | Where | Rebuilt from |
|---|---|---|
| The hub's mirror of the notes repo | `~/.local/share/stew/artifacts.git` | the notes remote |
| The transcripts checkout | `~/.local/share/stew/transcripts` | the transcripts remote (an export not yet pushed waits here) |
| The sockets | `~/.local/state/stew/` | systemd (Linux), the daemon (macOS) |
| The config | `~/.config/stew/config.yaml` | `services.stew.settings`, or written by hand |

**Transcripts** (`transcripts:` in the config, a repo of its own): every agent
conversation, exported hourly and at `down`.

```
<id>/<agent>-<session>.jsonl            a session that ran in that stew's place
<id>/<agent>-<session>.meta.json
<id>/claude-<session>/subagents/…       claude's sub-agents
unassigned/<node>/<site>/<project dir>/…   sessions that ran outside every stew
unassigned/<node>/<project dir>/…          on the host outside every site (`host_sessions:`)
```

The transcripts repo is shared between machines: `<node>` is the device's name (`node:` in
the config, default its hostname), and `<node>/<site>` a site's full name.

claude's jsonl is stored stripped, on the hub: `api-request-blob` lines (copies of what
claude sent) are dropped, `toolUseResult` (a second copy of each tool result) is removed,
and the data of images and documents (PDFs) is replaced by its size (`<N bytes dropped>`),
but that of images pasted into a user's own message; messages, thinking, tool calls, tool
results' text and every other line stay, in order. The `sha256` in its `.meta.json` is the
source file's, not the stored one's: it is what tells a changed session. claude only
appends, so a changed session is sent from where the stored part ends (`size`: the source's
bytes stored, whole lines) and appended after the stored file's first `stored_size` bytes; a
line still being written waits for the next export. Nothing is held in memory or copied on
the way: the site reads the file in place, the hub writes it a line at a time as it comes.
opencode's sessions are stored as exported.

## Giving old work a stew

Since a stew is its branch, work that did not start in stew gets one by making the
branch: `stew new --backlog --title … <repo urls>` makes the id, `stew.yaml`, the first
log line and a first lock, and the notes are added as ordinary commits (with the committer
date set, if the stew should sort by when the work happened). A branch written wholly by
hand works the same, as long as `stew.yaml` has its `state:`.
