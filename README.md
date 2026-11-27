# stew

Stews: workspaces of repo clones in a box (bento), each in a cell of its own, tracked as
branches of one artifacts repo. See the plan (`agents-in-forests-vy32:plan.md`, section stew) for the design.

- `crates/proto`: the protocol, JSON lines over a unix socket, one request per connection.
- `crates/stew`: the hub (`stew daemon`) and the host CLI, its client. Drivers in
  `src/driver/` (the trait; `host`, `bento`: cells of one box, against bento's CELLS.md on
  top of contracts.md v2); the commands in
  `src/ops.rs`; what runs where a stew lives (clones, the pushed check, stew's commit in
  `notes/`) in `src/scripts/*.sh`, run through the driver's `exec`.
- `crates/box`: the in-box client (bin `stew-box`, installed into boxes as `stew`, and in the
  host package as `libexec/stew/stew`, first on host-driver stews' `PATH`): `repos`, `info`,
  `new … [--brief f [--start]]`, `agent <id> "<task>"`, `ls --from .`, `skill`, and for
  its own stew `link <url>`, `needs <id>`, `done --note n`; `status [--json]`; `send <id>
  "text"|-f f [--re ref]`, `inbox [<ref>] [--all] [--json]` (a ref: shown and marked seen). It talks to
  `STEW_HUB` (`unix:<socket>`) with its stew's id (from `notes/stew.yaml` walking up) and
  `STEW_TOKEN`; the daemon takes a request as that stew's only with its token, and only for
  those calls.
- `src/runtime.rs`: the agent runtime, hc. The hub's core (`stew-hc.service`, hc's default
  session, the one herdr-app uses) gets each stew as a machine, via `stew exec <id>
  --no-start -- sh -c`, with one herdr space: a shell `stew-shell` at the root labelled
  `herdr.space=stew`/`herdr.tab=shell`, and each agent stew starts a tab of it (`herdr.tab=
  <name>`); every stew has its own hc session `stew-<id>` (`HC_SESSION` in a host stew's
  processes and in a cell's env), so stews sharing a machine have a core each. `src/agent.rs`:
  the agents' command lines.
- `src/transcripts.rs`: sessions export (`src/scripts/export.sh`, run through `exec`: claude's
  jsonl under `~/.claude/projects/`, opencode's `session list`/`export`, only sessions under
  the stew's root) into the hub's checkout of the transcripts repo,
  `<id>/<agent>-<session>.json[l]` plus `.meta.json`; on `stop`, `remove` (fail-closed) and
  hourly (`stew export --all`), committed daily or at once on `stop`/`remove`/`--push`.
- `skills/`: the stew skill (`stew skill` prints it) and hc's stub; `stew skills` assembles
  `~/.local/share/stew/skills/` from these two and the skills of your skills repo (`skills:
  <remote>` in config.yaml: each top-level dir with a `SKILL.md`, copied whole, links left
  out; the hub keeps a shallow checkout in `~/.local/share/stew/skills-repo` and fetches it
  on each `stew skills`, hourly). Boxes get the dir copied in at each boot (never mounted).
  The package carries stew's two in `share/stew/skills`, and
  `services.stew.hostSkills.enable` links them into the host's `~/.claude/skills/` and
  `~/.config/opencode/skills/` (off by default).
- `herdr/`: herdr-app's `stews` panel (`mods/stews`) and the `stews` layout (Herdr's main
  layout with the panel where spaces and agents were). An inbox of stews from `stew ls
  --closed --json` every 5 s: the open ones by recency, then those closed in the last two
  weeks; each on two lines (the title and its short id; its state or agents' status, site
  and age), a running one's agents (and their sub-agents) under it, a play button for a stopped one (`stew
  start`) or one on no site (`stew open`), and on right-click what fits its state: start, stop, open or reopen, remove,
  close (removing and closing a stew on a site take a second click).
  `services.stew.herdr.enable` links it into `~/.config/herdr-app/` (off by default); then
  `herdr-app do layout.switch '{"name":"stews"}'` once.

Development (no cargo on the host): `nix develop --no-pure-eval -c just test`, and
`just check` for fmt and clippy. The dev shell has hc; the runtime tests run their own hub
core in their own dirs. Packages: `nix build .#stew`, `.#stew-box`, `.#herdr-core`.

Commands: `stew new [repos…] --title t [--site s] [--branch[=name]] [--base b] [--brief f
[--start] [--agent a] [--model m] [--account n]]`, `agent <id> [--agent a] [--model m] [--account n] "<task>"`, `attach
<id>/<name>`, `skills`, `skill`, `open <id>
[--site s]`, `remove <id> [--force]`, `close <id> [--force] [--note n]`, `done <id> --note n`,
`link <id> <url>`, `needs <id> <other>`, `status [--json]`, `send <id> "text"|-f f [--re
ref]`, `inbox <id> [<ref>] [--all] [--json]`, `start <id>|--all`, `stop <id>`, `enter <id>`,
`exec <id> [--no-start] [-t] -- cmd…`, `export <id>|--all [--push]`, `title <id> <title>`, `ls [search] [-l]
[--closed] [--json]`, `ls --from <id>`, `daemon [--socket p] [--idle-exit s] [--fetch-every s]`.
`ls` lists every open stew wherever it is (running, stopped, or `removed`: on no site), never
looking into one: the daemon's state, the drivers', hc's agents, and each stew's notes branch
as the daemon last fetched it (every minute, and after its own pushes). One line per stew
(title, short id, site, state, agents); `-l` adds its README as it is, `--json` everything.
A done stew is in `ls` while it is on a site, else only with `--closed` (state `closed`).

The record in `stew.yaml` (stew writes it; agents use the commands): `started` (set when its
first agent starts), `links`, `needs` (stews it should be done after; `from` is its parent),
and `done: {date, note, commits}`. `done` refuses without a note, with anything unpushed,
and while stews started from it are not done; it records each clone's commit (on no site:
its recorded branches' heads). `close` is `remove` plus done (note `closed` by default);
`open` reopens a done stew (on its site already: only that). An old `state: closed` reads
as done on its `closed:` date. `status` groups every stew: done; waiting (a need not done,
or a child not done, also while its agents work); in progress (started); ready (not
started); each with its agents and its status line, the last notes commit's subject, and
under it the URLs of a stew's named ports while its box runs (`--json`: `ports: [{alias, port, repo, url}]`; also
in a stew's `info`). A URL is `http://<port-or-alias>.<short id>.stew:<proxy port>/`, the
same from the host and from inside the box (bento's proxy; aliases from `ports:` in a repo's
`bento.yaml`); host stews have none.

Inbox: `inbox/<YYYY-MM-DD-HHMM>-<sender>.md` on a stew's notes branch (sender: a stew's
short id, or the host's `$USER`; `-2`… when taken), a front matter `from`, `date` (UTC),
optional `re: <short id>/<name>`, and `seen: <date>` once its stew read it; never deleted.
The hub writes them through its mirror: `send` adds the file on the branch's tip with a
lease, made again on a tip that moved meanwhile; `inbox <ref>` in a stew sets `seen:` the
same way (the host's `inbox` only reads). Nothing announces a message; a stew sees its
inbox when it asks, or in `notes/inbox/` after a pull.
`--account n` (claude only, to spread usage over subscriptions) starts claude with
`CLAUDE_CODE_OAUTH_TOKEN` from `CLAUDE_ACCOUNT_<N>_TOKEN`, which bento's claude preset sets
per account; its terminal is `claude-<n>-<k>`. None given: `account:` in the config, else
the box's default account. An agent's own helpers (`hc run`) get the box's default.

Wherever a command takes an `<id>`, its short form works too: the four random chars at
its end (`k3fq` for `port-forwarding-k3fq`), unique among tracked stews (a claim skips a
short form in use). Long commands print their steps on stderr (`stew: <id>: …`; the
protocol's `Progress` lines, which the daemon also logs).

Sites (`sites:` in config.yaml; default `desktop: {driver: bento}`, `desktop-host: {driver:
host}`; `site:` picks the default): `{driver: bento, box: stews, via: ssh mac}`, `{driver:
host, root: ~/projects/stews}`. A bento site is one box (`box:`, default `stews`), every stew
on it a cell of that box named by its id (`bento cell create <box> <id> -e STEW_TOKEN=… -e
HC_SESSION=stew-<id> -e XDG_RUNTIME_DIR=/var/run/hc`: hc's sockets, short), its root `/workspace/<id>`; `exec`, `enter` and the hub's own commands
go through `bento exec|enter <box> --cell <id>`. stew never makes the box: `bento create
<box>` first (its disk size is fixed then); a stopped box is booted by creating a stew in it,
`start` and `exec`. `stop` stops the stew's cell (what runs in it), never the box; `remove`
removes the cell (`bento cell rm --force`, after stew's own pushed check). A stew in a box makes
its stews in the same box (`new` from a stew); others' go to the default site.

Units: `stew.socket` and `stew.service` (always on from login, socket-activated too; `services.stew.idleExit` brings back an idle exit), `stew-hc.service`
(the hub's hc core, always on) and `stew-hourly.timer` (`stew export --all`, then `stew
skills`), from `nix/units.nix`, installed by the home-manager module
(`homeManagerModules.default` = `.stew`, `services.stew.enable = true`, which also installs
hc). They name store paths only: ExecStart, and PATH from stew's own tools plus
`services.stew.agentPackages` (what host stews' agents get: claude, opencode, nix and the usual
command-line tools, by default) and `extraPackages` (bento's package when `programs.bento` is
enabled; a git helper the git config names without a path). `nix flake check` evaluates the
module and refuses profile paths in them. With bento's module imported, `services.stew.bento.enable`
(off by default: bento must be able to fetch and build the flake) adds stew's parts to `programs.bento.settings`: the `stew` channel to
`%t/stew/box.sock` (`bento.hubSocket`, default `/run/user/1000/stew/box.sock`), the tools
`stew` (`#stew-box`) and `hc` (`#herdr-core`) from `bento.flake` (this flake at its rev), the
skills dir copied (at each boot) to `~/.claude/skills` and `~/.config/opencode/skills`, and `STEW_HUB`.

claude-code is unfree, and it is in the default `agentPackages`: `services.stew.enable`
fails evaluation unless your pkgs allow it (`nixpkgs.config.allowUnfree = true`, or an
`allowUnfreePredicate` that accepts `claude-code`). Without unfree, set `agentPackages`
yourself and leave it out.

Config: `~/.config/stew/config.yaml` (`artifacts: <remote>`, `transcripts: <remote>`, `skills: <remote>`, `scan: <dir>|false`, `agent:`,
`model:`, `account:`, `runtime: hc|none`, ...),
the catalog in `~/.config/stew/repos.yaml` (nested groups; a string is a remote).
State: `~/.local/state/stew/state.json`; the artifacts mirror:
`~/.local/share/stew/artifacts.git`; the transcripts checkout:
`~/.local/share/stew/transcripts` (branch `main`); the socket: `$XDG_RUNTIME_DIR/stew/stew.sock`
(`STEW_SOCKET` overrides it for clients).
