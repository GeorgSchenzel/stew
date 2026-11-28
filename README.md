# stew

Stews: pieces of work for coding agents. A stew is the branch `stew/<id>` of one notes
repo; it is placed on a site (a cell of a bento box, or plain dirs on the host) or on none,
and can always be rebuilt from its branch. It is placed on the site that has a place of its
id (a cell, a dir): the hub asks the sites, it keeps no record. The design is in the plan (`PLAN.md` of the
`stews-in-one-sandbox` forest, sections The stew, Agents and herdr).

## A stew
The id is two random words (`brisk-otter`), from a list built in; it never changes. Its
branch holds:

| File | Writer | Holds |
|---|---|---|
| `stew.yaml` | stew once, at `new`; then Georg and agents | `state`, `title`, `summary`, `needs`, `from` |
| `LOG.md` | agents (stew writes the first line) | `- <date> <what happened>` |
| `stew.lock` | stew only | each clone: name, remote, branch, commit |
| `BRIEF.md` | stew at `new --brief` | what it started with |
| anything else | Georg and agents | notes |

`stew.yaml` as `new` writes it: `state: active` (`backlog` with `--backlog`), then
`title: '<title>'` and `from: <id>` only when there are ones. stew reads it leniently
(unknown keys ignored) and never writes it again; a branch whose `stew.yaml` has no `state:`
is not a stew (old stews are ignored, no migration). `state` is `backlog`, `active` or
`done`; a stew is blocked while a stew in its `needs` is not done.

`stew.lock` is a YAML list, every value single-quoted, no `branch` when HEAD is detached:

```yaml
- name: 'app'
  remote: 'https://github.com/owner/app'
  branch: 'feature/x'
  commit: '5f3c…'
```

It is written by a pre-commit hook in the placed stew's `notes/` clone (`src/scripts/lock.sh`,
installed by stew in `notes/.git/stew-hooks/` and set by `core.hooksPath` in that clone's
own config), so every notes commit records the clones beside it. `new` with repos writes a
first lock from `git ls-remote` (each repo's default branch and its head commit); `down`
brings notes/ up to its remote (a fast-forward), then writes, commits and pushes a last
one after the pushed check (taking its own commit back if the push fails), and checks the
branch is then all on its remote (any failure refuses `down`; notes/ must be on `stew/<id>`). A partial commit
(`git commit <paths>`) leaves the lock to the next whole one; a lock the hook left staged
is no finding of the pushed check.

## Commands
The same binary on the host and in a stew. In a stew it talks to `STEW_HUB`
(`unix:<socket>`; in a box the hub's socket for boxes, which takes only a short list, see
The hub) and knows its stew from its `notes/` branch.

| Command | What |
|---|---|
| `new [repos…] [--title t] [--brief f] [--backlog] [--site s] [--start [--agent a] [--model m]]` | an id and its branch; placed unless `--backlog` (on `--site`, else the caller's own site, else the default; refused while a site can't be asked); `--start` an agent on the brief; prints the id |
| `up <id> [--site s]` | placed already (a site has its place): started, the notes hook set again (once notes/ is checked to be this stew's: a clone of its own of the notes remote on `stew/<id>`), reconnected; `--site` naming another site refuses. Else placed from its lock (a branch's head wins over the locked commit; a branch gone from its remote is cloned at the default, with a warning; a detached HEAD at its commit; a locked remote that can't be reached refuses, naming `stew repo drop`), refused while a site can't be asked |
| `down <id> [--force]` | the pushed check, its machine forgotten by the hub's core, its agents and everything else in it stopped (bento: `cell stop`; on a host its hc core, and the processes still there are named), the site's sessions exported (refused only over its own), the check again, the last lock committed and pushed, then off its site; HOME is left alone |
| `repo add [<id>] <repo>` | clone a repo into a placed stew (in a stew: its own) |
| `repo drop [<id>] <repo> [--force]` | take a repo (its clone's name in the lock) out of a stew: placed, after that clone's pushed check, the clone removed (the next notes commit or `down` records the lock); not placed, a new lock on its branch through the hub's mirror |
| `agent <id> [--agent a] [--model m] "<task>"` | an agent in a placed stew, a tab of its herdr space |
| `status [<id>] [--json]` | the board (by state; placement, blocked, summary, repos, last log line), or one stew in full (its log; while it is up, the TCP ports something listens on in it, each with its URL) |
| `repo ls` | the repos stews have used, from their locks |
| `exec <id> [--no-start] [-t] -- cmd…`, `enter <id>`, `attach <id>/<name>` | run in a placed stew; an agent's terminal |
| `export [--push]` | every site's sessions to the transcripts repo (hourly) |
| `daemon [--socket p] [--box-socket q]` | the hub (on `q` too for boxes; none given: no box socket) |

A repo is a URL, or a name: the repo's name, or `owner/name` when two used repos share it,
resolved against the locks on the hub's mirror.

## The hub
`stew daemon`, on two sockets (systemd's, told apart by their names `host` and `box`; in
the foreground `--socket` and `--box-socket`). The host's (`~/.local/state/stew/stew.sock`)
is the host CLI's and host stews' (the host driver's `STEW_HUB`: the host is no sandbox)
and takes everything. The boxes' (`~/.local/state/stew/box.sock`, the bento channel's host
end, which every process in every cell reaches) takes only: `status`, `repo ls`; `new`
without `--site` (`--backlog`, or placed on the caller's own site; `--start`, `--agent`,
`--model` allowed); `up` without `--site` (on the caller's own site); `repo add`; `repo
drop` without `--force`; `agent` for a stew placed on the caller's own site. Anything else
(`down`, any `--force`, any `--site`, `export`, `exec`, `enter`, `attach`) is
refused as not available from a box. The caller's own site is the one the stew it names
(its `notes/` branch, the caller's own word) is placed on, as the sites say (when they
can't tell, refused), and it must be a sandbox (a box); `repo add` and `repo drop` from a box refuse a stew placed on a site that is not. So
a box can't cause anything on a host site (`src/daemon.rs`: `box_may`, `Hub::box_call`).
Known limit: bento's channels are global, so all boxes share the one box socket; with a
second box, a box could name a stew of the other. One box is what exists.

Every request carries the client's protocol version; any other is refused with a word to
rebuild. The hub keeps no state of its own: a mirror of the notes repo
(`~/.local/share/stew/artifacts.git`, fetched when status asks and it is older than 15 s)
and the transcripts checkout (`~/.local/share/stew/transcripts`), both rebuildable from
their remotes. Where a stew is placed, the sites say (`bento cell ls`, which lists a
stopped box's cells too, as `down`; a host site's dirs), asked each time: a site that
can't be asked is a warning in `status`, and `new` and `up` of a stew no site lists refuse
naming it (it could be there); an id two sites list is an error naming both. An older
hub's `~/.local/state/stew/state.json` is ignored (and left there).

- `src/ops.rs`: new, up, down, add, agent, export; `src/status.rs`: status and repos;
  `src/show.rs`: how the CLI prints them; `src/notes.rs`: the stew's files.
- `src/driver/`: sites. `bento`: one box (`box:`, default `stews`), each stew a cell of it
  named by its id (`bento cell create <box> <id> -e HC_SESSION=stew-<id> -e
  XDG_RUNTIME_DIR=/var/run/hc`), its root `/workspace/<id>`; stew never makes the box
  (`bento create <box>` first). `host`: plain dirs (`root:`, default `~/projects/stews`),
  no cell, no URLs. Status asks each site once (`bento cell ls`); its word for a stew is
  bento's (`up`, `down` while the box is stopped), `up` for a host dir.
- `src/scripts/`: what runs where a stew lives, through the driver's exec: `clone.sh`
  (notes with the hook, the clones), `lock.sh`, `inspect.sh` (the pushed check: fail-closed,
  never a ref or file changed, its fetched refs dropped even when stopped), `export.sh`.
- `src/runtime.rs`: hc. The hub's core (`stew-hc.service`, hc's default session) gets each
  placed stew as a machine, reached through `stew exec <id> --no-start -- sh -c`, with one
  herdr space (a shell `stew-shell` labelled `herdr.space=stew`/`herdr.tab=shell`; each
  agent stew starts a tab of it). Each stew has its own core (`HC_SESSION=stew-<id>`) where
  it lives; `down` stops it. `src/agent.rs`: the agents' command lines (claude, opencode).
- `src/transcripts.rs`: one pass per site (`export.sh` outside every cell) over every
  session there (in a box all of HOME; on a host what ran in the site's dir), claude's jsonl
  files and opencode's sessions, filed as `<id>/<agent>-<session>.json[l]` plus
  `.meta.json` by the stew whose root they ran under, the rest as
  `unassigned/<site>/<project dir>/`; hourly
  and at `down` (which refuses unless its own stew's sessions went), committed daily or at
  once. Claude's sub-agents (`<session>/subagents/<agent>.jsonl`) go to
  `<id>/claude-<session>/subagents/<agent>.jsonl`, with our `.meta.json` and claude's own as
  `.claude-meta.json`; tool outputs (`tool-results/`) never.
- `skills/`: the stew skill and hc's stub, in the package (`share/stew/skills`); the
  module links them into the host's skills dirs (`hostSkills`), and a box gets a copy of
  the host's skills dir at each boot (`bento.skillsFrom`): what the host's agent has, the
  boxed agent has.
- `herdr/`: herdr-app's `stews` panel and layout. The panel polls `stew status --json`
  (every 5 s) and lists the stews by state (active, backlog, done; each by its last
  commit): title and id, then the site, a blocked marker, the last log line. A placed stew
  is a card with its agents and their sub-agents from herdr (its space is the machine
  named by its id); a click focuses the pane or the space. Its only actions: the play
  button on a stew that is not placed (`stew up`), and "Take down" on a placed one
  (`stew down`, on a second click; a refusal is a toast with stew's words). The board
  state is changed in `stew.yaml`, not here. `gpui-kit.d.ts` (the mod API's types, for
  the editor with `jsconfig.json`) is written by herdr-app and gitignored.

## Config
`~/.config/stew/config.yaml`: `artifacts:` (the notes repo), `transcripts:`,
`site:` (the default), `agent:`, `model:`, `sites:` (default `desktop: {driver: bento}`
and `desktop-host: {driver: host}`), e.g. `{driver: bento, box: stews}`,
`{driver: host, root: ~/projects/stews}`. Unknown keys are ignored (an older config's
`skills:` too).

`host_sessions: {claude: [~/.claude, ~/.claude-2]}` (off when absent) adds a host pass to
`stew export` (hourly): every claude config dir listed has its `projects/` read (each real
dir once, however many configs link to it; no link below it followed; never written),
sessions and sub-agents, no `tool-results/`. With it, **every claude conversation on the
host goes into the transcripts repo**: one that ran in a host site's stew under that stew
(as that site's pass files it, never twice), everything else under
`unassigned/<host name>/<project dir>/`. opencode has no host pass. A problem in it is a
warning, never a refusal of `down`.

## Nix
`homeManagerModules.default` (`services.stew.enable`): the package, hc, and the units
(`nix/units.nix`): `stew.socket` (`%S/stew/stew.sock`, named `host`), `stew-box.socket`
(`%S/stew/box.sock`, named `box`) and `stew.service` (both sockets), `stew-hc.service`
(the hub's hc core), `stew-hourly.timer` (`stew export`). They name
store paths only; PATH is stew's own tools plus `agentPackages` (what host stews' agents
get) and `extraPackages` (bento when `programs.bento` is enabled). claude-code is unfree
and in the default `agentPackages`. `services.stew.bento.enable` adds stew's parts to
bento's config: the `stew` channel to the hub's box socket (`bento.hubSocket`, default
`~/.local/state/stew/box.sock`), the tools `stew` and `hc` from `bento.flake`, a copy of
the host's skills dir in both agents' skills dirs at each boot (`bento.skillsFrom`,
default `~/.claude/skills`; bento follows the links in it; a missing dir fails a box's
boot), `STEW_HUB`. `hostSkills.enable` (on by default with `bento.enable`) and
`herdr.enable` link the skills and the panel.

Development (no cargo on the host): `nix develop --no-pure-eval -c just test`, and
`just check` for fmt and clippy. The tests use scratch remotes in temp dirs, their own
HOME, XDG dirs and sockets, the host driver and a stand-in bento; the agents test runs its
own hc cores (hc is in the dev shell). Packages: `nix build .#stew`, `.#herdr-core`.
