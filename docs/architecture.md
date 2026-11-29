# stew, bento and wok: how they fit

stew is used with two other tools, each its own repo. This page is the whole picture; each
README has its tool's detail.

## The three tools

| | is | runs | knows of the others |
|---|---|---|---|
| **stew** | pieces of work: a branch of notes each, placed somewhere or not | a daemon on the host (the hub), one CLI on the host and in boxes | bento's CLI and config schema |
| **[bento](https://github.com/GeorgSchenzel/bento)** | boxes (VMs) with cells, one cell per piece of work | a CLI; nothing resident on the host | neither |
| **[wok](https://github.com/GeorgSchenzel/wok)** | jobs from a box on the host's GPU or desktop, jailed | a process per job, started by systemd on a connection | bento's channel option only |

```
host    stew CLI ── stew.sock ──┐
        herdr panel ────────────┤ stew daemon (the hub) ── bento CLI ── box
                                │        └── plain dirs (host stews)
                                └── hc core (agents' terminals)
        wok.socket ── one `wok daemon` per connection ── bwrap jail ── GPU, desktop

box     cell per stew: /workspace/<id>, own network namespace, own dockerd
        /run/bento/stew.sock ── vsock ── box.sock ── the hub (a short list of calls)
        /run/bento/wok.sock  ── vsock ── wok.socket
        proxy :7080 ── published on the box's loopback address on the host
```

## The seams

1. **stew places through a driver**, two of them: `bento` (a cell of one box, by bento's
   CLI: `cell create/rm/ls/stop`, `exec --cell`, `start`) and `host` (plain dirs, no
   cell, no isolation; for what cannot run in a box).
2. **bento knows neither stew nor wok.** Its interface is its CLI (commands, exit codes,
   `--json`) and its config schema (`channels`, `tools`, `copy`, `env`, `git`, agents).
3. **Wiring is in the dependent tool's nix module**: stew's and wok's modules write their
   channel and tools into `programs.bento.settings`.
4. **A box reaches the hub by one socket with its own call type** (`BoxCall`): `status`,
   `repo ls`, `new`, `up`, `repo add`, `repo drop`, `agent`. `down`, `export`, `exec`,
   `--site`, `--force` cannot be said there. The site is the socket's, never the caller's
   word. Cells of one box share the channel: a cell is no limit against another cell.
5. **A box reaches wok by one socket**: a framed protocol, files in and results out as tar
   streams; the daemon never reads a tree from a box or a job outside the jail.
6. **bento decides what a box has** (agents, their tokens and accounts, permission
   settings, tools); **stew starts agents and archives** their sessions. On a host site
   an agent is what is on the login shell's PATH.
7. **The hub owns the view**: `status --json` is the board with its groups, order and
   `busy`; the CLI and the panel render it.

## Where state is

| What | Where | If lost |
|---|---|---|
| A stew: notes, state, which repos | branch `stew/<id>` of the notes repo | it is the truth |
| Where a stew is placed | nowhere: the sites are asked (`bento cell ls`, a host site's dirs) | — |
| A stew's working trees | its place: `/workspace/<id>` in the box, or `<root>/<id>` on the host | unpushed work is gone; `down` refuses to remove it |
| Boxes: data disk (workspace, HOME, store), records | `~/.local/share/bento` | as above, for every stew in the box |
| The hub's mirror and transcripts checkout | `~/.local/share/stew` | rebuilt from the remotes, less an export not yet pushed |
| Conversations | the transcripts repo, hourly and at `down` | — |
| wok | `~/.local/state/wok`, scratch | nothing |
| Config | home-manager (bento, the units); `~/.config/stew/config.yaml` by hand | — |

What to persist across reboots is in each README's Install section.

## What must hold, and where it is kept

- **Work that is not pushed is never deleted**: `down`'s pushed check (`inspect.sh`, run
  twice, fail-closed) before a place is removed; bento never reformats a data disk, and
  `rm` stops when the sandbox cannot be removed.
- **Every conversation is archived**: one export pass per site, hourly and at `down`,
  which refuses unless its own stew's sessions went.
- **An agent cannot widen its reach**: the VM (no host dir mounted writable, tokens read
  by bento on the host); the box socket's call type; wok's jail. A host stew has no such
  limit.
- **Colleagues see ordinary git**: everything of stew is in the notes repo; clones are
  plain clones.
- **Nothing depends on how an agent was started**: a cell's env, tools and credentials
  are the box's; the notes hook is git's; `stew` finds its stew from `notes/`.
- **Two machines, nothing that git cannot rebuild**: the hub keeps no record; an id is
  claimed by a push with a lease; boxes are made from the config alone.

## A stew, made by hand

For work that did not start in stew. A stew is its branch; everything else follows.

- **The id**: at most 32 characters of `a-z`, `0-9` and `-` (no leading, trailing or
  double dash, not `t<digits>`). stew makes two words (`brisk-otter`); any id of that
  form works. It is the branch's, the cell's and the dir's name.
- **The branch** `stew/<id>` in the notes repo, with:
  - `stew.yaml`: `state:` is required (`backlog`, `active`, `done`); `title`, `summary`,
    `needs` (ids), `from` (an id) as wanted. Unknown keys are ignored.
  - `LOG.md`: lines `- <date> <what happened>`; the board shows the last.
  - `stew.lock`, for a stew with repos: a YAML list, every value single-quoted, `name` and
    `remote` per repo, `branch` and `commit` when known. `up` clones from it; a branch's
    head wins over the locked commit.
  - Any other file is notes.
- **Dates**: the board orders by the committer date of the branch's last commit, so set
  `GIT_COMMITTER_DATE` (and the author date) to place old work where it belongs.
- **Simplest way**: `stew new --backlog --title … <repo urls>` makes the id, the branch,
  `stew.yaml` and a first lock; then add the notes as ordinary commits.
- **Placing**: `stew up <id>` clones from the lock. A clone made by hand beside a placed
  stew's `notes/` is recorded in the lock at the next notes commit, like one stew made.

## What is not there

- No DNS on the host for `*.stew` (bento sets none up).
- No `claude` wrapper that switches accounts (the tokens are in every exec's env).
- One site of boxes can be wired per machine (bento's channels are the same for every
  box).
