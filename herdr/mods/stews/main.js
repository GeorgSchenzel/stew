// Stews by board state (active, backlog, done), each by recency. A placed stew is a card with
// its agents inside; one that is not placed has a play button (`stew up`), a placed one a
// "Take down" that runs `stew down` on a second click. The list comes from
// `stew status --json`; agents and their status from Herdr.

import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { agents, terminals, spaces, run, exec, theme, notify, setAgentOrder, focused } from "herdr";

const POLL = 5000;
// up builds and clones, down checks and exports: give them herdr's longest wait.
const LONG = 600000;
const STATES = ["active", "backlog", "done"];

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

// What stew said, its progress lines (`stew: <id>: …`, all before the answer) left out.
function said(r, id) {
  const lines = (r.stderr || r.stdout || "").trim().split("\n");
  let i = 0;
  while (i < lines.length - 1 && lines[i].startsWith(`stew: ${id}: `)) i++;
  return lines.slice(i).slice(-12).join("\n") || `exit ${r.code}`;
}

export default class Stews extends View {
  init(_props, cx) {
    this.stews = [];
    this.problem = null;
    this.busy = {}; // id -> what stew is doing to it
    this.armed = null; // the stew whose "Take down" was clicked once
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
          this.stews = JSON.parse(r.stdout).stews ?? [];
          this.problem = null;
        } else {
          // the daemon not running, a version it refuses: its last line
          this.stews = [];
          this.problem = (r.stderr || r.stdout).trim().split("\n").pop().replace(/^stew: /, "") || `exit ${r.code}`;
        }
      } catch (e) {
        this.stews = [];
        this.problem = String(e);
      }
      this.asking = false;
      cx.notify();
    });
  }

  // `stew <verb> <id>`, the row busy meanwhile; what goes wrong becomes a toast.
  act(cx, verb, s, doing) {
    if (this.busy[s.id]) return;
    this.busy[s.id] = doing;
    this.armed = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const r = await exec("stew", [verb, s.id], { timeout: LONG });
        if (r.code !== 0) {
          notify({ title: `stew ${verb} ${s.id}: ${r.code === 2 ? "refused" : "failed"}`, body: said(r, s.id), level: r.code === 2 ? "warning" : "error", timeout: 30000 });
        }
      } catch (e) {
        notify({ title: `stew ${verb} ${s.id}`, body: String(e), level: "error" });
      }
      delete this.busy[s.id];
      cx.notify();
      this.refresh(cx);
    });
  }

  // The first click arms it for a few seconds, the second takes the stew down.
  down(cx, s) {
    if (this.armed === s.id) return this.act(cx, "down", s, "taking down");
    this.armed = s.id;
    cx.notify();
    cx.timer.after(4000, (cx) => {
      if (this.armed === s.id) { this.armed = null; cx.notify(); }
    });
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
  // marker, the last log line or the summary, and its button.
  stewHead(t, s, mine) {
    const up = s.live === "up";
    const busy = this.busy[s.id];
    const armed = this.armed === s.id;
    const st = top(mine.map((a) => a.status));
    const where = s.site && (s.live && !up ? `${s.site} (${s.live})` : s.site);
    const line = (s.last ?? "").replace(/^- /, "") || s.summary;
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
        .on_click((_e, cx) => { cx.stop_propagation(); this.act(cx, "up", s, "placing"); })
        .child(svg("mods/stews/play.svg").size(12))))
      .when(!busy && Boolean(s.site), (el) => el.child(div().id(`down-${s.id}`).flex_none().px(5).h(16).rounded(4)
        .flex().items_center().text_size(10.5)
        .text_color(armed ? t.blocked : s.state === "done" ? t.foreground : t.dim)
        .hover((el) => el.bg(t.raised).text_color(armed ? t.blocked : t.foreground))
        .tooltip("Take it off its site (stew down: refuses on unpushed work)")
        .on_click((_e, cx) => { cx.stop_propagation(); this.down(cx, s); })
        .child(armed ? "Click again" : "Take down")));
    return v_flex().gap(2).child(first).child(second);
  }

  // A placed stew: a card, its agents inside under a line. Click: its space.
  card(t, s, space, mine, agentRows) {
    const on = Boolean(space?.active);
    return v_flex().id(`stew-${s.id}`).mb(6).flex_none().rounded(10).overflow_hidden()
      .bg(t.background).border_1().border_color(on ? t.accent : t.border)
      .child(div().id(`head-${s.id}`).px(10).py(8)
        .when(Boolean(space), (el) => el.cursor_pointer().hover((el) => el.bg(t.hover))
          .on_click(() => run("space.select", { id: space.id })))
        .child(this.stewHead(t, s, mine)))
      .when(agentRows.length > 0, (el) => el.child(v_flex().py(3).border_t(1).border_color(t.border).children(agentRows)));
  }

  // A stew that is not placed: a plain row.
  row(t, s) {
    return div().id(`stew-${s.id}`).px(10).py(6).flex_none().rounded(8)
      .hover((el) => el.bg(t.hover))
      .child(this.stewHead(t, s, []));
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
    // the board's columns, then any other state stew.yaml names
    const states = [...STATES, ...new Set(this.stews.map((s) => s.state).filter((s) => !STATES.includes(s)))];
    const rows = states.flatMap((state) => {
      const these = this.stews.filter((s) => s.state === state).sort((a, b) => b.updated - a.updated);
      return these.length ? [this.section(t, state, these.length), ...these.map(item)] : [];
    });
    setAgentOrder(order);
    return v_flex().size_full().min_h(0).bg(t.chrome).text_size(13)
      .child(h_flex().px(16).h(36).pt(10).flex_none().items_center()
        .child(div().text_size(11.5).font_medium().text_color(t.dim).child("Stews")))
      .when(Boolean(this.problem), (el) => el.child(div().id("problem").px(16).text_size(12).text_color(t.blocked).truncate()
        .tooltip(this.problem).child(this.problem)))
      .when(!this.problem && !this.stews.length, (el) => el.child(div().px(16).text_size(12).text_color(t.dim)
        .child("No stews yet: `stew new` makes one.")))
      .child(v_flex().id("stews-list").flex_1().min_h(0).px(8).overflow_y_scrollbar().children(rows));
  }
}
