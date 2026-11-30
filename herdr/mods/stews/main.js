// The board as `stew status --json` gives it: the stews by state, in the hub's order, each
// with what the hub is doing to it. A placed stew is a card: its repos as they are now (a
// line each, notes last: branch, ● changed files, ↑n not pushed, ✓ clean and pushed), then
// its agents; one that is not placed has a play button (`stew up`) and its lock's repos in a
// tooltip. A right-click opens a stew's menu (a Popover of this mod's own: Herdr's menu mod
// has only its items): not placed, Open, its state, Delete… (`stew set <id> state=deleted`);
// placed, Close… (`stew down <id> --done`), Take down, Push all, Pull all (`stew push`/`pull
// <id>`: a toast with its lines unless every repo went), Add repo… (`stew repo add`), its
// state. The + in the header is `stew new`. What stew refuses is a toast. Agents and their
// status come from Herdr.

import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex, Popover, InputState, Input } from "gpui-base";
import { agents, terminals, spaces, run, exec, theme, notify, setAgentOrder, focused } from "herdr";

const POLL = 5000;
// up builds and clones, down checks and exports: give them herdr's longest wait.
const LONG = 600000;

const RANK = { blocked: 4, done: 3, working: 2, idle: 1 };
const top = (sts) => sts.reduce((m, s) => ((RANK[s] ?? 0) > (RANK[m] ?? 0) ? s : m), null);

// From the agents mod: a sub-agent without a pane isn't in agents(); error counts as
// blocked, and it's never done (its parent's done is the news).
const kidStatus = (k, listed) => {
  const s = listed.get(k.address) ?? k.status;
  return s === "error" ? "blocked" : s === "done" ? "idle" : s;
};

// The agent's icon from the app's program table: a one-color glyph or a picture.
function icon(p, size, color) {
  if (!p?.icon) return null;
  return p.tint ? svg(p.icon).size(size).flex_none().text_color(color) : image(p.icon).w(size).h(size).flex_none();
}

// Its tab's name when someone named it, else the agent's own title, else the program.
function agentName(a) {
  if (a.tab_name && !/^\d+$/.test(a.tab_name)) return a.tab_name;
  const live = (a.title ?? "").replace(/^[^\p{L}\p{N}]+/u, "").trim();
  return live || a.program?.name || a.address;
}

// What stew said: its last lines.
const said = (r) => (r.stderr || r.stdout || "").trim().split("\n").slice(-12).join("\n") || `exit ${r.code}`;

// A line of `stew push`/`pull` for a repo that went (or had nothing to do), nothing left.
const went = /^[^:]+: (pushed|nothing to push|up to date|fast-forwarded)( \([^)]*\))?$/;

// A lock entry: `app@feature/x`, `app@5f3c1a2b` (detached), `app`.
const locked = (e) => e.branch ? `${e.name}@${e.branch}` : e.commit ? `${e.name}@${e.commit.slice(0, 8)}` : e.name;

export default class Stews extends View {
  init(_props, cx) {
    this.groups = [];
    this.sites = []; // where a stew can be placed, the default first
    this.defaultSite = null;
    this.problem = null;
    this.menu = null; // the stew whose menu is open: { id, step } (step: "close", "delete", "add", "site")
    this.newMenu = false; // the +'s menu: which site
    this.making = false; // a `stew new` from the +
    this.repo = InputState.new({ placeholder: "A URL, or a repo's name" });
    this.repo.on("submit", (_e, cx) => this.addRepo(cx));
    this.folded = new Set(); // agents with their sub-agents folded away
    this.refresh(cx);
    cx.timer.every(POLL, (cx) => this.refresh(cx));
  }

  refresh(cx) {
    if (this.asking) return;
    this.asking = true;
    cx.spawn(async (cx) => {
      try {
        const r = await exec("stew", ["status", "--json"], { timeout: 20000 });
        if (r.code === 0) {
          const board = JSON.parse(r.stdout);
          this.groups = board.groups ?? [];
          this.sites = board.sites ?? [];
          this.defaultSite = board.default_site ?? null;
          this.problem = null;
        } else {
          // the daemon not running, a version it refuses: its last line
          this.groups = [];
          this.problem = (r.stderr || r.stdout).trim().split("\n").pop().replace(/^stew: /, "") || `exit ${r.code}`;
        }
      } catch (e) {
        this.groups = [];
        this.problem = String(e);
      }
      this.asking = false;
      cx.notify();
    });
  }

  // `stew <args…>`; what goes wrong becomes a toast (unless `result` takes the answer and
  // says so). The row is busy while the hub says so (asked again once the command has had
  // time to reach it); `then` runs when it ends.
  act(cx, args, then, result) {
    this.menu = null;
    cx.notify();
    const what = `stew ${args.join(" ")}`;
    for (const ms of [300, 1500]) cx.timer.after(ms, (cx) => this.refresh(cx));
    cx.spawn(async (cx) => {
      try {
        const r = await exec("stew", args, { timeout: LONG });
        if (result?.(r)) {
          // said
        } else if (r.code !== 0) {
          notify({ title: `${what}: ${r.code === 2 ? "refused" : "failed"}`, body: said(r), level: r.code === 2 ? "warning" : "error", timeout: 30000 });
        }
      } catch (e) {
        notify({ title: what, body: String(e), level: "error" });
      }
      then?.();
      this.refresh(cx);
    });
  }

  // `stew push|pull <id>`: silent when every repo went (its marks show it), else a toast with
  // a line per repo.
  sync(cx, s, what) {
    this.act(cx, [what, s.id], null, (r) => {
      const lines = (r.stdout ?? "").trim().split("\n").filter(Boolean);
      if (!lines.length) return false;
      if (r.code === 0 && lines.every((l) => went.test(l))) return true;
      notify({ title: `stew ${what} ${s.id}${r.code === 0 ? "" : `: ${r.code === 2 ? "refused" : "failed"}`}`, body: lines.join("\n"), level: r.code === 0 ? "info" : "warning", timeout: 30000 });
      return true;
    });
  }

  // The +: a new stew, no title, no repos, on `site` (none: the default; stew says when
  // there is none).
  make(cx, site) {
    this.newMenu = false;
    if (this.making) return;
    this.making = true;
    this.act(cx, site ? ["new", "--site", site] : ["new"], () => { this.making = false; });
  }

  // A site's name in a menu, the default marked.
  siteName(name) {
    return name === this.defaultSite ? `${name} (default)` : name;
  }

  addRepo(cx) {
    const repo = this.repo.value().trim();
    const id = this.menu?.id;
    if (repo && id) this.act(cx, ["repo", "add", id, repo]);
  }

  // A step of the menu in place of its items: a confirmation, or the repo to add.
  step(cx, s, step) {
    this.menu = { id: s.id, step };
    if (step === "add") {
      this.repo.set_value("");
      this.repo.focus();
      cx.timer.after(100, () => this.repo.focus());
    }
    cx.notify();
  }

  // A stew's menu: [label, what it does].
  items(s) {
    const states = s.state === "backlog" ? ["active"] : s.state === "active" ? ["backlog"] : ["backlog", "active"];
    const set = states.map((st) => [st === "backlog" ? "Move to backlog" : "Make active", (cx) => this.act(cx, ["set", s.id, `state=${st}`])]);
    if (!s.site) {
      const on = this.sites.length > 1 ? [["Open on…", (cx) => this.step(cx, s, "site")]] : [];
      return [["Open", (cx) => this.act(cx, ["up", s.id])], ...on, ...set, ["Delete…", (cx) => this.step(cx, s, "delete")]];
    }
    // placed is meant to be running: what brings it back when it can't be reached
    const back = s.problem ? [["Reconnect", (cx) => this.act(cx, ["up", s.id])]] : [];
    return [
      ...back,
      ["Close…", (cx) => this.step(cx, s, "close")],
      ["Take down", (cx) => this.act(cx, ["down", s.id])],
      ["Push all", (cx) => this.sync(cx, s, "push")],
      ["Pull all", (cx) => this.sync(cx, s, "pull")],
      ["Add repo…", (cx) => this.step(cx, s, "add")],
      ...set,
    ];
  }

  button(t, id, label, primary, onClick) {
    return h_flex().id(id).h(28).px(12).items_center().rounded(7).border_1()
      .border_color(primary ? t.solid : t.input).bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : t.foreground).text_size(12).cursor_pointer()
      .hover((el) => el.opacity(0.88)).on_click((_e, cx) => onClick(cx)).child(label);
  }

  menuBody(t, s) {
    const step = this.menu?.step;
    const name = s.title ? `${s.title} (${s.id})` : s.id;
    const box = v_flex().id(`menu-${s.id}-body`).p(5).rounded(8).bg(t.popover).border_1().border_color(t.border).text_size(12.8).text_color(t.foreground);
    const cancel = (cx) => { this.menu = null; cx.notify(); };
    if (step === "close" || step === "delete") {
      const [title, detail, label, args] = step === "close"
        ? [`Close ${name}?`, "Takes it off its site (refused while anything in it is not pushed) and sets its state to done.", "Close", ["down", s.id, "--done"]]
        : [`Delete ${name}?`, `It is hidden from the board; its branch stays (stew set ${s.id} state=backlog brings it back).`, "Delete", ["set", s.id, "state=deleted"]];
      return box.w(280).p(12).gap(10)
        .child(div().text_size(13.5).font_semibold().child(title))
        .child(div().text_size(12).text_color(t.muted).child(detail))
        .child(h_flex().gap(8).justify_end()
          .child(this.button(t, "menu-no", "Cancel", false, cancel))
          .child(this.button(t, "menu-yes", label, true, (cx) => this.act(cx, args))));
    }
    if (step === "add") {
      return box.w(300).p(12).gap(10)
        .child(div().text_size(13.5).font_semibold().child(`Add a repo to ${name}`))
        .child(Input.new(this.repo).h(32).px(8).rounded(7).border_1().border_color(t.accent).bg(t.background).text_size(12.5))
        .child(h_flex().gap(8).justify_end()
          .child(this.button(t, "menu-no", "Cancel", false, cancel))
          .child(this.button(t, "menu-yes", "Add", true, (cx) => this.addRepo(cx))));
    }
    if (step === "site") {
      const sites = this.sites.map((n) => [this.siteName(n), (cx) => this.act(cx, ["up", s.id, "--site", n])]);
      return this.list(t, box.child(this.menuTitle(t, "Open on")), `menu-${s.id}-site`, sites);
    }
    return this.list(t, box, `menu-${s.id}`, this.items(s));
  }

  // A small heading over a menu's items.
  menuTitle(t, text) {
    return div().px(8).pt(3).pb(2).text_size(11).text_color(t.dim).child(text);
  }

  // A menu's items in `box`: [label, what it does].
  list(t, box, id, items) {
    return box.w(200).children(items.map(([label, run], i) => h_flex().id(`${id}-${i}`).h(29).px(8).rounded(6).items_center()
      .cursor_pointer().hover((el) => el.bg(t.hover))
      .on_click((_e, cx) => run(cx))
      .child(label)));
  }

  // The +: a click makes a stew on the default site; a right-click asks which site.
  newButton(t) {
    const button = div().id("new-stew").flex_none().p(3).rounded(5).text_color(t.muted)
      .hover((el) => el.bg(t.raised).text_color(t.foreground))
      .tooltip(this.sites.length > 1 ? "A new stew, on the default site (stew new); right-click: on which site" : "A new stew (stew new)")
      .on_click((_e, cx) => this.make(cx))
      .child(this.making
        ? svg("mods/workspace-chrome/spinner.svg").size(13).text_color(t.muted).spin(900)
        : svg("mods/workspace-chrome/plus.svg").size(13));
    if (this.sites.length < 2) return button;
    const box = v_flex().id("new-menu-body").p(5).rounded(8).bg(t.popover).border_1().border_color(t.border).text_size(12.8).text_color(t.foreground)
      .child(this.menuTitle(t, "New on"));
    const sites = this.sites.map((n) => [this.siteName(n), (cx) => this.make(cx, n)]);
    return Popover.new("new-menu").mouse_button("right").anchor("top_right")
      .open(this.newMenu)
      .on_open_change((now, cx) => { this.newMenu = now; cx.notify(); })
      .trigger(button)
      .content(this.newMenu ? this.list(t, box, "new-menu", sites) : div());
  }

  // `trigger` with the stew's menu on a right-click.
  withMenu(t, s, trigger) {
    const open = this.menu?.id === s.id;
    return Popover.new(`menu-${s.id}`).mouse_button("right").anchor("top_left")
      .open(open)
      .on_open_change((now, cx) => {
        this.menu = now ? { id: s.id, step: null } : null;
        cx.notify();
      })
      .trigger(trigger)
      .content(open ? this.menuBody(t, s) : div());
  }

  // Live sub-agents of `addr`, depth first, each with the tree lines in front of it.
  tree(all, addr, lead = []) {
    const kids = all.filter((k) => k.parent === addr && k.state === "live");
    return kids.flatMap((k, i) => {
      const last = i === kids.length - 1;
      return [{ t: k, lines: [...lead, last ? "└" : "├"] }, ...this.tree(all, k.address, [...lead, last ? "" : "│"])];
    });
  }

  // From the agents mod: a spinner while working, a mark when blocked, a ring when idle, a dot when done.
  status(t, st) {
    if (st === "working") return svg("mods/workspace-chrome/spinner.svg").size(12).mx(1).flex_none().text_color(t.working).spin(900);
    if (st === "blocked") return div().size(14).flex_none().rounded(4).bg(t.blocked + "26").text_size(10.5).font_bold().text_color(t.blocked).flex().items_center().justify_center().child("!");
    if (st === "idle") return div().size(7).mx(3).flex_none().rounded(4).border(1.5).border_color(t.idle ?? t.dim);
    return div().size(7).mx(3).flex_none().rounded(4).bg(st === "done" ? t.done : t.dim + "00");
  }

  agentRow(t, a, subs) {
    const pic = icon(a.program, 15, t.foreground);
    const open = !this.folded.has(a.address);
    return h_flex().id(`ag-${a.address}`).px(10).h(28).flex_none().items_center().gap(8).text_size(12.5)
      .when(a.focused, (el) => el.bg(t.selected))
      .cursor_pointer().hover((s) => s.bg(t.hover))
      .on_click(() => run("pane.focus", { pane: a.pane }))
      .when(Boolean(pic), (el) => el.child(pic))
      .child(div().flex_1().min_w(0).truncate().text_color(a.status === "idle" && !a.focused ? t.muted : t.foreground).child(agentName(a)))
      .when(subs.length > 0, (el) => el.child(div().id(`fold-${a.address}`).h(18).px(3).gap(3).flex().items_center().rounded(4).text_size(11)
        .text_color(open ? t.dim : (t[top(subs.map((s) => kidStatus(s.t, this.listed)))] ?? t.dim))
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click((_e, cx) => {
          cx.stop_propagation();
          this.folded.has(a.address) ? this.folded.delete(a.address) : this.folded.add(a.address);
          cx.notify();
        })
        .child(svg(`mods/workspace-chrome/chevron-${open ? "down" : "right"}.svg`).size(11).flex_none())
        .when(!open, (el) => el.child(String(subs.length)))))
      .child(this.status(t, a.status));
  }

  subRow(t, s, shown) {
    const k = s.t;
    const pic = icon(k.program, 13, t.foreground);
    const on = k.address === shown;
    return h_flex().id(`sub-${k.address}`).pl(18).pr(10).h(25).flex_none().items_center().text_size(12)
      .when(on, (el) => el.bg(t.raised))
      .hover((st) => st.bg(t.hover))
      .on_click(() => (this.listed.has(k.address) ? run("pane.focus", { terminal: k.address }) : run("terminal.peek", { terminal: k.address })))
      .children(s.lines.map((l) => div().self_start().mt(-4).w(9).h(17).mr(4).flex_none()
        .when(Boolean(l), (el) => el.border_l(1.5).border_color(t.input))
        .when(l === "└" || l === "├", (el) => el.border_b(1.5).rounded_bl(6))))
      .when(Boolean(pic), (el) => el.child(div().mr(7).child(pic)))
      .child(div().flex_1().truncate().text_color(on ? t.foreground : t.muted).child(k.name || k.template || k.program?.name || k.address))
      .child(this.status(t, kidStatus(k, this.listed)));
  }

  // A small faint word.
  tag(t, text, color) {
    return div().flex_none().text_size(11).text_color(color ?? t.dim).child(text);
  }

  // Two lines: the title with its id on the right; under it where it is placed, a blocked
  // marker, the last log line or the summary, and (not placed) its play button.
  stewHead(t, s, mine) {
    // placed means running: the dot while it can be reached, else why not
    const up = Boolean(s.site) && !s.problem;
    const busy = s.busy;
    const st = top(mine.map((a) => a.status));
    const where = s.site && (s.problem ? `${s.site}: ${s.problem}` : s.site);
    // a stew.yaml that does not read: why, in place of its log
    const line = s.error || (s.last ?? "").replace(/^- /, "") || s.summary;
    const words = [busy && `${busy}…`, where, s.state === "done" && s.site && "done, still placed", line];
    const first = h_flex().gap(8).items_center()
      .when(up, (el) => el.child(div().size(7).flex_none().rounded(4).bg(t.ansi2)))
      .child(div().flex_1().min_w(0).truncate()
        .when(Boolean(s.site), (el) => el.text_size(13.5).font_semibold().text_color(t.foreground))
        .when(!s.site, (el) => el.text_color(s.state === "done" ? t.dim : t.muted))
        .child(s.title || s.id))
      .when(Boolean(s.title), (el) => el.child(this.tag(t, s.id)));
    const second = h_flex().h(18).gap(6).items_center()
      .when(up, (el) => el.pl(15))
      .when(Boolean(busy), (el) => el.child(svg("mods/workspace-chrome/spinner.svg").size(11).flex_none().text_color(t.muted).spin(900)))
      .when(Boolean(s.error), (el) => el.child(div().id(`broken-${s.id}`).flex_none().px(5).h(16).rounded(4).bg(t.blocked + "26")
        .text_size(10.5).font_semibold().text_color(t.blocked).flex().items_center()
        .tooltip(`stew.yaml does not read: ${s.error}`).child("broken")))
      .when(s.blocked?.length > 0, (el) => el.child(div().id(`blocked-${s.id}`).flex_none().px(5).h(16).rounded(4).bg(t.blocked + "26")
        .text_size(10.5).font_semibold().text_color(t.blocked).flex().items_center()
        .tooltip(`needs ${s.blocked.join(", ")}`).child("blocked")))
      .child(div().id(`said-${s.id}`).flex_1().min_w(0).truncate().text_size(11).text_color(s.site || busy ? t.muted : t.dim)
        .when(Boolean(line), (el) => el.tooltip(line))
        .child(words.filter(Boolean).join(" · ")))
      .when(up && Boolean(st), (el) => el.child(this.status(t, st)))
      .when(!busy && !s.site, (el) => el.child(div().id(`up-${s.id}`).flex_none().p(3).rounded(5)
        .text_color(t.muted).hover((el) => el.bg(t.raised).text_color(t.foreground))
        .tooltip("Place it (stew up)")
        .on_click((_e, cx) => { cx.stop_propagation(); this.act(cx, ["up", s.id]); })
        .child(svg("mods/stews/play.svg").size(12))));
    return v_flex().gap(2).child(first).child(second);
  }

  // A repo of a placed stew as it is now: its name, its branch (or detached commit), then ●
  // changed files, ↑n not pushed, ✓ neither. The tooltip: the full branch and its remote.
  repoRow(t, s, c) {
    const branch = c.detached ? `(detached ${c.branch})` : c.branch || "(no commit)";
    const tip = [`${c.name}: ${c.detached ? `detached at ${c.branch}` : c.branch || "no commit yet"}`,
      c.detached ? null : c.upstream ? `tracks ${c.upstream}` : "no upstream",
      c.remote].filter(Boolean).join(" · ");
    return h_flex().id(`repo-${s.id}-${c.name}`).px(10).h(20).flex_none().items_center().gap(8)
      .text_size(11).text_color(t.muted).tooltip(tip)
      .child(div().w(64).flex_none().truncate().child(c.name))
      .child(div().flex_1().min_w(0).truncate().child(branch))
      .child(h_flex().flex_none().gap(6).items_center()
        .when(c.dirty, (el) => el.child(div().size(6).flex_none().rounded(3).bg(t.ansi3)))
        .when(c.ahead > 0, (el) => el.child(div().text_color(t.foreground).child(`↑${c.ahead}`)))
        .when(!c.dirty && !c.ahead, (el) => el.child(div().text_color(t.ansi2).child("✓"))));
  }

  // A placed stew: a card, its repos under a line, its agents under another. Click: its
  // space; right-click: its menu.
  card(t, s, space, mine, agentRows) {
    const repos = s.clones ?? [];
    const on = Boolean(space?.active);
    return v_flex().id(`stew-${s.id}`).mb(6).flex_none().rounded(10).overflow_hidden()
      .bg(t.background).border_1().border_color(on ? t.accent : t.border)
      .child(this.withMenu(t, s, div().id(`head-${s.id}`).px(10).py(8)
        .when(Boolean(space), (el) => el.cursor_pointer().hover((el) => el.bg(t.hover))
          .on_click(() => run("space.select", { id: space.id })))
        // no space: hc lost it (a reboot, a box that stopped); a click brings it back
        .when(!space && !s.busy, (el) => el.cursor_pointer().hover((el) => el.bg(t.hover))
          .tooltip(`Not connected${s.problem ? ` (${s.problem})` : ""}: click to reconnect (stew up)`)
          .on_click((_e, cx) => this.act(cx, ["up", s.id])))
        .child(this.stewHead(t, s, mine))))
      .when(repos.length > 0, (el) => el.child(v_flex().py(3).border_t(1).border_color(t.border)
        .children(repos.map((c) => this.repoRow(t, s, c)))))
      .when(agentRows.length > 0, (el) => el.child(v_flex().py(3).border_t(1).border_color(t.border).children(agentRows)));
  }

  // A stew that is not placed: a plain row, its lock's repos in a tooltip; right-click: its
  // menu.
  row(t, s) {
    const repos = s.repos ?? [];
    return this.withMenu(t, s, div().id(`stew-${s.id}`).px(10).py(6).flex_none().rounded(8)
      .hover((el) => el.bg(t.hover))
      .when(repos.length > 0, (el) => el.tooltip(`repos: ${repos.map(locked).join(", ")}`))
      .child(this.stewHead(t, s, [])));
  }

  section(t, id, n) {
    return h_flex().id(`sec-${id}`).px(10).pt(10).pb(4).flex_none().gap(6).items_center().text_size(11).font_medium()
      .child(div().text_color(t.dim).child(id[0].toUpperCase() + id.slice(1)))
      .child(div().text_color(t.dim).opacity(0.7).child(String(n)));
  }

  render(cx) {
    const t = theme();
    const list = agents();
    this.listed = new Map(list.map((a) => [a.address, a.status]));
    const all = terminals();
    const shown = focused()?.agent;
    const byMachine = new Map(spaces().filter((s) => s.machine).map((s) => [s.machine, s]));
    const order = [];
    const item = (s) => {
      if (!s.site) return this.row(t, s);
      const space = byMachine.get(s.id);
      const mine = space ? list.filter((a) => a.space === space.id) : [];
      // a kept sub-agent (with a pane) shows in its parent's tree, not twice
      const nested = new Set(mine.flatMap((a) => this.tree(all, a.address).map((x) => x.t.address)));
      const leads = mine.filter((a) => !nested.has(a.address));
      order.push(...leads.map((a) => a.address));
      const agentRows = leads.flatMap((a) => {
        const subs = this.tree(all, a.address);
        return [this.agentRow(t, a, subs), ...(this.folded.has(a.address) ? [] : subs.map((x) => this.subRow(t, x, shown)))];
      });
      return this.card(t, s, space, mine, agentRows);
    };
    const rows = this.groups.flatMap((g) => [this.section(t, g.state, g.stews.length), ...g.stews.map(item)]);
    setAgentOrder(order);
    return v_flex().size_full().min_h(0).bg(t.chrome).text_size(13)
      .child(h_flex().pl(16).pr(14).h(36).pt(10).flex_none().items_center()
        .child(div().flex_1().text_size(11.5).font_medium().text_color(t.dim).child("Stews"))
        .child(this.newButton(t)))
      .when(Boolean(this.problem), (el) => el.child(div().id("problem").px(16).text_size(12).text_color(t.blocked).truncate()
        .tooltip(this.problem).child(this.problem)))
      .when(!this.problem && !this.groups.length, (el) => el.child(div().px(16).text_size(12).text_color(t.dim)
        .child("No stews yet: + (`stew new`) makes one.")))
      .child(v_flex().id("stews-list").flex_1().min_h(0).px(8).overflow_y_scrollbar().children(rows));
  }
}
