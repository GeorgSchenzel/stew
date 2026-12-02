# Stews

You are in a stew when your working dir, or a dir above it, holds `notes/stew.yaml`: that
dir is the stew's root, its name the stew's id, `notes/` its notes. Then:

- Files worth keeping (plans, findings, reports, pages you build) go in `notes/`,
  committed; scratchpads and /tmp are lost.
- `notes/stew.yaml`: title and summary set at the start, changed only when the plan
  shifts. `notes/LOG.md`: one line per milestone, not per step.
- Start sub-agents, siblings and tabs with `hc`, their working dir in the stew (its root
  or below); a box has no herdr-app. Sessions started elsewhere are not exported.
- Load the `stew` skill before changing notes, repos or state, starting agents, or closing.
