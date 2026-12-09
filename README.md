# stew

Stews: pieces of work for coding agents. A stew is the branch `stew/<id>` of one notes
repo; it is placed on a site (a cell of a bento box, or plain dirs on the host) or on none,
and can always be rebuilt from its branch. It is placed on the site that has a place of its
id (a cell, a dir): the hub asks the sites, it keeps no record.

What a stew is, the files on its branch, the layout of a placed stew and where the rest of
the data is: [docs/stews.md](docs/stews.md).

## A stew
The id is two random words (`brisk-otter`), from a list built in; it never changes. Its
branch holds:

| File | Writer | Holds |
|---|---|---|
| `stew.yaml` | stew at `new`, its `state:` line at `set` and `down --done`; then Georg and agents | `state`, `title`, `summary`, `needs`, `from` |
| `LOG.md` | agents (stew writes the first line) | `- <date> <what happened>` |
| `stew.lock` | stew only | each clone: name, remote, branch, commit |
| `BRIEF.md` | stew at `new --brief` | what it started with |
| anything else | Georg and agents | notes |

`stew.yaml` as `new` writes it: `state: active` (`backlog` with `--backlog`), then
`title: '<title>'` and `from: <id>` only when there are ones. stew reads it leniently
(unknown keys ignored); after `new` it writes only the `state:` line (`set`, `down
--done`: that line alone, the rest of the file as it was). `state:` is required: a branch whose
`stew.yaml` does not read (no YAML mapping, no `state:`) is a warning of `status` (from
a box: only its own branch's) and is not listed. `state` is `backlog`, `active`,
`done` or `deleted` (not on the board, no warning; `status <id>` shows it, the branch
stays); a stew is blocked while a stew in its `needs` is not done.

`stew.lock` is a YAML list, every value single-quoted, no `branch` when HEAD is detached:

```yaml
- name: 'app'
  remote: 'https://github.com/owner/app'
  branch: 'feature/x'
  commit: '5f3c…'
```

It is written by a pre-commit hook in the placed stew's `notes/` clone: one line, `exec
stew hook`, which runs `src/scripts/lock.sh` as the `stew` on PATH has it (installed by
stew in `notes/.git/stew-hooks/` and set by `core.hooksPath` in that clone's
own config), so every notes commit records the clones beside it. `new` with repos writes a
first lock that names each repo and its remote (a branch and a commit come with the first
notes commit; a repo that can't be cloned fails after the id is claimed, and `stew up`
tries again). After
`down`'s pushed check the hub reads the clones once more (`lock.sh print`) and writes the
last lock itself (with `--done` and the state done, in the same commit), as a commit on
the branch's tip on the remote through its mirror, as it
does for `repo drop` of a stew that is not placed (no commit when the branch has that lock;
a push that fails refuses `down`). A partial commit (`git commit <paths>`) leaves the lock
to the next whole one; a lock the hook left staged is no finding of the pushed check.

## Commands
The same binary on the host and in a stew (on a terminal it prints the hub's steps as it
goes). In a stew it talks to `STEW_HUB` (a socket's path; in a box the hub's socket for its
site's boxes, which takes only a short list, see The hub) and knows its stew from its `notes/` branch.

| Command | What |
|---|---|
| `new [repos…] [--title t] [--brief f] [--backlog] [--site s] [--account n] [--start [--agent a] [--model m]]` | an id and its branch; placed unless `--backlog` (on `--site`, else the caller's own site, else the default; refused while a site can't be asked); `--start` an agent on the brief; `--account` the claude account of everything in it (below); prints the id |
| `up <id> [--site s]` | placed already (a site has its place): started and reconnected; `--site` naming another site refuses. Else placed from its lock (a branch's head wins over the locked commit; a branch gone from its remote is cloned at the default, with a warning; a detached HEAD at its commit; a locked remote that can't be reached refuses, naming `stew repo drop`), refused while a site can't be asked or its state is `deleted` |
| `reconnect` | every placed stew started (a stopped box with placed stews boots) and connected again, the machines of stews placed nowhere forgotten; `stew-reconnect` (Nix) runs it at login. A placed stew is meant to be running: after a reboot, a box that stopped, a core that lost its state. Host only |
| `down <id> [--force] [--done]` | the pushed check, its machine forgotten by the hub's core, its agents and everything else in it stopped (bento: `cell stop`; on a host its hc core, and the processes still there are named), the site's sessions exported (refused only over its own), the check again, the last lock written on its branch by the hub (`--done`: and `state: done`, in that commit; a refused `down` changes nothing), then off its site; HOME is left alone. `up` keeps the state it finds |
| `set <id> state=<s>` | `backlog`, `active`, `done` or `deleted` (refused while placed); any other key is refused. Not placed: a commit on its branch through the hub's mirror; placed: a commit in its `notes/`, pushed from there when that push carries it alone (`notes/` ahead of its remote already: committed, not pushed, a warning; `src/scripts/set.sh`; refused on uncommitted changes to its `stew.yaml` or a push that does not go, which leaves `notes/` as it was; no hook, no other file). Host only |
| `push <id>` | a stew that is up: in each clone, then `notes/`, the branch it is on pushed to its upstream (one without: to origin, else its only remote, under its own name, its upstream set); never forced, a detached HEAD skipped, uncommitted files left and named (`down` still refuses them); a line per repo (`pushed`, `nothing to push`, `rejected: …`, `skipped: …`), refused (2) when one was rejected or failed (`src/scripts/sync.sh`) |
| `pull <id>` | a stew that is up: in each clone, then `notes/`, its upstream's remote fetched and the branch fast-forwarded only (`merge --ff-only`: changed files git need not touch stay); diverged, changed files in the way, no upstream, detached: left as it is and named; a line per repo, refused (2) when a fetch failed |
| `repo add [<id>] <repo>` | clone a repo into a placed stew (in a stew: its own) |
| `repo drop [<id>] <repo> [--force]` | take a repo (its clone's name in the lock) out of a stew: placed, after that clone's pushed check, the clone removed (the next notes commit or `down` records the lock); not placed, a new lock on its branch through the hub's mirror |
| `agent <id> [--agent a] [--model m] [--account n] "<task>"` | an agent in a placed stew, a tab of its herdr space |
| `status [<id>] [--json]` | the board (by state; placement as the site's full name `<node>/<site>`, blocked, summary, repos, last log line), or one stew in full (its log; while it is up, the TCP ports something listens on in it, each with its URL, and its repos as they are now). `--json` is the board as the hub computes it for every view: `groups` (`active`, `backlog`, `done`, then any other state by name), each with its `stews` by their last commit, a stew with `busy` while a command works on it, one whose `stew.yaml` does not read in state `broken` (listed first) with its `error`, a placed one with `problem` while it can't be reached (`box stopped`, `not connected`, or hc's state and why; the board says `[<site>, <problem>: stew up <id>]`), and, while it is up, `clones`: each clone, then `notes/` as `notes`, `{name, branch, detached, dirty, ahead, upstream, remote}` (local only, no fetch: `branch` the short commit when detached, `dirty` changed or untracked files, `ahead` the commits not on its upstream's tracking ref, without one not on any remote ref; `src/scripts/repos.sh`, one exec per stew, at most every 30 s and again after a command on it; one that fails is a warning). A stew that is not up has its lock's `repos` only. Beside `groups`: `sites`, the names of the sites (the default first) and `default_site` |
| `repo ls` | the repos stews have used, from their locks |
| `exec <id> [--no-start] [-t] -- cmd…`, `enter <id>` | run in a placed stew; a shell in it (an agent's terminal: `hc attach <id>/<name>`) |
| `export [--push]` | every site's sessions to the transcripts repo (hourly) |
| `hook` | what the notes hook runs (git calls it): refuses a commit whose staged `stew.yaml` does not read, then writes the lock |
| `daemon [--socket p] [--box-socket site=q]…` | the hub (on `q` too, for the boxes of `site`; none given: no box socket) |

A repo is a URL, or a name: the repo's name, or `owner/name` when two used repos share it,
resolved against the locks on the hub's mirror.

**Accounts** (`--account <name>`): which claude account an agent runs on, for this
placement or this launch only: never written to `stew.yaml`, the lock or any config.
`new --account` puts `CLAUDE_ACCOUNT=<name>` in the stew's cell env (bento: `cell create
-e`), so every `claude` in it, `hc run -- claude …` too, runs on that account until the
stew goes `down` (`up` places it without one); `agent --account` sets it for that agent
alone (`env CLAUDE_ACCOUNT=<name> <agent> …`), over the cell's. The box's `claude` wrapper
(bento's claude preset) reads it; `--model` routed by bento's `modelAccounts` wins over it.

## The hub
`stew daemon`, on the host's socket and one for each site of boxes (systemd's, told apart
by their names: `host`, else the site's; without socket activation, as in the foreground
or under launchd, it binds them itself: `--socket` (default the host's) and `--box-socket
site=path`). The host's (`~/.local/state/stew/stew.sock`) is the host CLI's and host stews'
(the host driver's `STEW_HUB`: the host is no sandbox) and takes every call
(`proto::Call`). A site's (`~/.local/state/stew/box.sock`, the bento channel's host end,
which every process in every cell reaches) reads the same request as a `proto::BoxCall`:
`status` (the whole board, but of the branches' warnings only its own stew's), `repo ls`,
`new` (`--backlog`, or placed; `--start`, `--agent`, `--model`, `--account` allowed), `up`, `repo add`,
`repo drop`, `agent`, `push` and `pull` (of its own stew only). That type has no `down`, `set`, `export`, `exec`
or `enter`, no `--site` and no `--force`: a request with one of them does not parse and is
refused as not available from a box. The site is the socket's, never the caller's word:
`new` and `up` place there, and a stew a call names must be on that site or on none
(`Hub::box_dispatch`, `src/daemon.rs`). A socket whose site is not a bento one takes
nothing. bento's channels are the same for every box, so today one site of boxes can be
wired (the module's, the bento site in `settings.sites`; two are an evaluation error); a
second needs its own socket unit and a channel per box from bento.

Every request carries the client's protocol version; any other is refused with a word to
rebuild. The hub keeps no state of its own: a mirror of the notes repo
(`~/.local/share/stew/artifacts.git`, fetched in the background every minute while status
is asked for, backing off to 10 min while the remote fails; status reads it as it is and
never waits on the network, a failed fetch is a warning) and the transcripts checkout (`~/.local/share/stew/transcripts`), both rebuildable from
their remotes. Where a stew is placed, the sites say (`bento cell ls`, which lists a
stopped box's cells too, as `down`; a host site's dirs), asked each time: a site that
can't be asked is a warning in `status`, and `new` and `up` of a stew no site lists refuse
naming it (it could be there); an id two sites list is an error naming both.

- `src/ops.rs`: new, up, down, add, set, push and pull, agent, export; `src/status.rs`: status (the board: its
  groups, order and what is busy, for the CLI and the panel alike) and repos;
  `src/show.rs`: how the CLI prints them; `src/notes.rs`: the stew's files.
- `src/driver/`: sites. `bento`: one box (`box:`, default `stews`), each stew a cell of it
  named by its id (`bento cell create <box> <id> -e HC_SESSION=stew-<id> -e
  XDG_RUNTIME_DIR=/var/run/hc`), its root `/workspace/<id>`. The site names its box, so
  a stew placed there (`new`, `up` of one no site lists) makes it when bento says there is
  none (`bento create <box>`, its disk size from bento's config; the first time takes a few
  minutes: about 1 GB is downloaded and the box's tools are built); nothing else does
  (`status`, `down`, `repo ls`, `exec`, `enter`), and a box's socket places only on its own
  site. `host`: plain dirs (`root:`, default `~/projects/stews`),
  no cell, no URLs. Status asks each site once (`bento cell ls`); its word for a stew is
  bento's (`up`, `down` while the box is stopped), `up` for a host dir.
- `src/scripts/`: what runs where a stew lives, through the driver's exec: `clone.sh`
  (notes with the hook, the clones), `lock.sh`, `inspect.sh` (the pushed check: fail-closed,
  never a ref or file changed, its fetched refs dropped even when stopped), `export.sh`,
  `set.sh` (`set`'s commit in a placed stew's `notes/`), `repos.sh` (status's repo state,
  never a fetch), `sync.sh` (`push`, `pull`).
- `src/runtime.rs`: hc. The hub's core (`stew-hc.service`, hc's default session) gets each
  placed stew as a machine, reached through `stew exec <id> --no-start -- sh -c`, with one
  herdr space (a shell `stew-shell` labelled `herdr.space=stew`/`herdr.tab=shell`; each
  agent stew starts a tab of it). Each stew has its own core (`HC_SESSION=stew-<id>`) where
  it lives; `down` stops it. `src/agent.rs`: the agents' command lines (claude, opencode, antigravity: `agy -i
  <task>`); antigravity's sessions are not exported yet (they stay on the box's disk).
- `src/transcripts.rs`: one pass per site (`export.sh` outside every cell) over every
  session there (in a box all of HOME; on a host what ran in the site's dir), claude's jsonl
  files and opencode's sessions, filed as `<id>/<agent>-<session>.json[l]` plus
  `.meta.json` by the stew whose root they ran under, the rest as
  `unassigned/<node>/<site>/<project dir>/` (the site's full name: the repo is shared
  between machines); hourly
  and at `down` (which refuses unless its own stew's sessions went), committed daily or at
  once. Claude's sub-agents (`<session>/subagents/<agent>.jsonl`) go to
  `<id>/claude-<session>/subagents/<agent>.jsonl`, with our `.meta.json` and claude's own as
  `.claude-meta.json`; tool outputs (`tool-results/`) never. claude's jsonl is stored
  stripped (`strip_claude`: no `api-request-blob` lines, no `toolUseResult`, no image or
  document data but images pasted into a user's message); the `sha256` in its `.meta.json`
  is the source file's. A changed one is sent from `size` (the source's bytes stored) and
  appended after `stored_size`; `send`'s output is streamed (`driver::run_stream`, stopped
  after 5 minutes without a byte) and written as it comes, a line at a time.
- `skills/`: the stew skill and hc's stub, in the package (`share/stew/skills`); the
  module links them into one shared host dir (`hostSkills.dir`, `~/.agents/skills`). The
  host's agents read that dir (their skills dirs linked to it by the user's config), and
  bento copies it into each box agent's skills dir at each boot
  (`programs.bento.skillsFrom`): stew knows no agent's skills path.
- `agents/AGENTS.md`: the agents' global instructions, the few rules every agent in a stew
  follows without loading a skill (keep files in `notes/`, log milestones, start agents with
  hc in the stew, when to load the skill): stew's part of each agent's global instructions,
  merged with the user's own and other tools' parts by Nix. On the host the module adds it
  to home-manager's `programs.claude-code.context` and `programs.opencode.context` (written
  to `~/.claude/CLAUDE.md` and `~/.config/opencode/AGENTS.md` with `programs.<agent>.enable`)
  and writes agy's `~/.gemini/AGENTS.md`; in boxes it adds it to bento's
  `programs.bento.instructions` (with `bento.enable`), which bento copies to each box
  agent's global file at each boot.
- `herdr/`: herdr-app's `stews` panel and layout. The panel polls `stew status --json`
  (every 5 s) and renders the board as it comes (the hub's groups, their order and
  `busy`): title and id, then the site, a blocked marker, the last log line. A placed stew
  is a card with its repos as they are now (`clones`: a line each, `notes` last, its branch
  or detached commit, `●` changed files, `↑n` not pushed, `✓` clean and pushed; a tooltip
  with the full branch and its remote), then its agents and their sub-agents from herdr
  (its space is the machine named by its id); a click focuses the pane or the space. A stew
  that is not placed is a row, its lock's repos in a tooltip. Its actions: the play button
  on a stew that is not placed (`stew up`); a right-click menu (a Popover of the panel's
  own), not placed: Open (the default site), Open on… (with several sites: which one; `stew up
  <id> --site s`), Move to backlog / Make active, Delete… (confirmed; `stew set <id>
  state=deleted`), placed: Reconnect (while it can't be reached; `stew up`), Close… (confirmed; `stew down <id> --done`), Take down (`stew
  down`), Push all, Pull all (`stew push`/`pull <id>`: silent when every repo went, else a
  toast with its lines), Add repo… (a URL or name; `stew repo add`), Move to backlog /
  Make active (`stew set <id> state=…`); and the + in its header, `stew new` (no title, no repos: placed on
  the default site; a right-click, with several sites: on which one). A placed stew has the
  green dot while it can be reached, else the site says why; a card with no space (hc lost
  it) reconnects on a click. A refusal is a toast with stew's words. `gpui-kit.d.ts` (the mod API's types, for
  the editor with `jsconfig.json`) is written by herdr-app and gitignored.

## Config
`~/.config/stew/config.yaml` (with nix: `services.stew.settings`, Install): `artifacts:`
(the notes repo), `transcripts:`, `node:` (this device's name, default its hostname),
`default_site:`, `agent:`, `model:`, `sites:` (by name, e.g. `bento: {driver: bento,
box: stews}`, `host: {driver: host, root: ~/projects/stews}`). Without `sites:` there is
none: `new` makes backlog stews only and what places one refuses, saying so; `status`,
`repo ls` and the board work (a hub-only machine). `default_site:` is the site a stew is
placed on when none is named (optional with one site: that one); with several and none,
what places a stew without `--site` refuses, naming them. Unknown keys are ignored at the
top level (an old `site:` among them) and errors inside `sites:` and `host_sessions:`. A
site's full name is `<node>/<site>`: the board, `status --json` and the transcripts' paths
use it, to tell machines apart; the command line and the config name a site by its own
name (`--site bento`).

`host_sessions: {claude: [~/.claude, ~/.claude-2]}` (off when absent) adds a host pass to
`stew export` (hourly): every claude config dir listed has its `projects/` read (each real
dir once, however many configs link to it; no link below it followed; never written),
sessions and sub-agents, no `tool-results/`. With it, **every claude conversation on the
host goes into the transcripts repo**: one that ran in a host site's stew under that stew
(as that site's pass files it, never twice), everything else under
`unassigned/<node>/<project dir>/`. opencode has no host pass. A problem in it is a
warning, never a refusal of `down`.

## Install
Linux (systemd) or macOS (launchd): x86_64-linux, aarch64-linux, aarch64-darwin. With
home-manager:

```nix
# flake.nix
inputs.stew.url = "github:GeorgSchenzel/stew";
# home-manager
imports = [ inputs.stew.homeManagerModules.default ];
services.stew.enable = true;
services.stew.bento.enable = true;   # with bento's module imported: boxes reach the hub
services.stew.settings = {           # config.yaml (Config, above)
  artifacts = "git@gitlab.com:me/agent-notes.git";
  transcripts = "git@gitlab.com:me/agent-transcripts.git";
  default_site = "bento";
  sites = {
    bento = { driver = "bento"; box = "stews"; };   # the boxes bento.enable wires
    host = { driver = "host"; root = "~/projects/stews"; };
  };
};
```

`settings` is written to `~/.config/stew/config.yaml` as YAML, its keys as Config has
them; at least `artifacts` and `transcripts`. Without `settings` the module writes no file
and one written by hand is read. On the login shell's PATH the hub needs git,
ssh and, for box sites, bento; for host stews also the agents. The options are under Nix,
below.

What must outlive a reboot (with impermanence: persist it):

- `~/.local/share/stew`: the notes mirror and the transcripts checkout. Both come from
  their remotes, but an export that could not be pushed waits in the checkout.
- `~/.config/stew/config.yaml`, unless `settings` (or your own config) writes it.
- The dirs of the host sites (default `~/projects/stews`): host stews' work is there.
- What `host_sessions:` reads (`~/.claude/projects`, …), until the hourly export has it.
- Box sites keep everything in bento's home; see bento's README.

- `~/.local/state/herdr-core`: the hc cores' state, the hub's machines and each host stew's
  terminals. With it a reboot brings the stews back by itself (hc redials its machines, a
  kept shell is started again); without it `stew-reconnect` connects them again at
  login, each with a new shell. The agents that ran are gone either way.

Not needed: `~/.local/state/stew` (the sockets; systemd or the daemon makes them). On
macOS bento's box addresses need their `lo0` aliases again after a boot (bento's README).

## Nix
`homeManagerModules.default` (`services.stew.enable`): the package, hc, `settings` as
`~/.config/stew/config.yaml`, and the units
(`nix/units.nix`): `stew.socket` (`%S/stew/stew.sock`, named `host`), with `bento.enable`
`stew-box.socket` (`%S/stew/box.sock`, named after the bento site) and `stew.service`
(its sockets), `stew-hc.service`
(the hub's hc core), `stew-reconnect.service` (`stew reconnect`, at login),
`stew-hourly.timer` (`stew export`). On macOS the same as launchd agents in the login
session (`nix/launchd.nix`, labels `org.nix-community.home.<name>`, logs
`~/Library/Logs/stew-<name>.log`): `stew` (the daemon, binding its sockets itself, restarted
when it fails), `stew-hc`, `stew-reconnect` (at login, after the daemon's socket is there)
and `stew-hourly` (on the hour; one missed while asleep runs at wake). There `herdr-core
serve` hands the core to launchd and exits (at once while a core runs), so `stew-hc` is a
watchdog: `serve` at login and every 60 s. ExecStart (ProgramArguments) names store paths;
the daemon and the core are started through the user's login shell (`$SHELL -lc 'exec
…'`; launchd: the shell of the user's record when SHELL is unset), so their PATH is the one
a terminal has. An agent in a host stew inherits the core's, so
it may run what the user may; the daemon finds git, ssh, hc, `stew`, bento and opencode
(for the export of a host site's sessions) there, by name. Agents in boxes get their
tools from bento's config.
`services.stew.bento.enable` (with bento's module imported) wires the bento site of
`settings.sites` (exactly one: bento's channels are the same for every box, so a second, or
none, is an evaluation error): its box socket, and stew's parts of
bento's config: the `stew` channel to the hub's box socket (`bento.hubSocket`, default
`~/.local/state/stew/box.sock`), the tools `stew` and `hc` from `bento.flake`,
`STEW_HUB`. Skills in boxes are bento's (`programs.bento.skillsFrom =
"~/.agents/skills"`); `services.stew.bento.skillsFrom` is gone. `hostSkills.enable` (on by
default with `bento.enable`) links the stew and herdr-core skills into `hostSkills.dir`
(default `.agents/skills` under HOME); `hostInstructions.enable` (on with `hostSkills`)
adds `agents/AGENTS.md` to `programs.claude-code.context` and `programs.opencode.context`
(a home-manager that has them; a warning when `programs.<agent>.enable` is off, since the
file is then not written; give your own text `lib.mkAfter` to put it after stew's) and
writes `~/.gemini/AGENTS.md` (agy's own text stays in `GEMINI.md`); with `bento.enable` it
adds the same part to `programs.bento.instructions` (a bento that has the option).
`hostInstructions.file` and `hostInstructions.links` are gone, and `~/.agents/AGENTS.md`
is no longer written; `herdr.enable` the panel.

Development (no cargo on the host; Linux or macOS): `nix develop --no-pure-eval -c just test`, and
`just check` for fmt and clippy. The tests use scratch remotes in temp dirs, their own
HOME, XDG dirs and sockets, the host driver and a stand-in bento; the agents test runs its
own hc cores (hc is in the dev shell). Packages: `nix build .#stew`, `.#herdr-core`.
