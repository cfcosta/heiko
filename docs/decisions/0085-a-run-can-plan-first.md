# 0085: A run can plan first, and works once its plan is approved

- Status: accepted. Builds on
  [0048](0048-a-todo-plugin-like-beads.md)'s gate example and
  [0054](0054-state-machines-in-luau-plugins.md)'s machines. The plan is
  data in the run's state ([0045](0045-everything-is-a-plugin.md)), so
  the phone draws it as the desktop does.
- Date: 2026-12-11

## Context

Some work should not start until the person agrees how it will be done:
a migration, a change across repositories, anything costly to undo. The
person can ask the agent for a plan in words today, but nothing stops
the agent from editing files in the same turn, and an approval said in
the chat is not bound to the plan it answered. If the agent changes the
plan afterwards, the old "yes" still reads as consent.

## Decision

- **A built-in plugin, `heiko-plan`, off by default** like the goal and
  the schedule: turned on under Plugins, then `/plan <task>` in a run or
  the new-run composer turns *plan first* on for that run.
- **The plan is versioned.** `plan_propose { plan }` (kind `people`)
  adds a version written by the agent; the person's Edit, saved, adds a
  version written by them. A version is never changed; the run keeps the
  last 20, numbered on from the first.
- **An approval names one version.** The banner's and the inbox's
  Approve carry `{ version }`. It approves only the latest version, and
  only while it waits: an Approve drawn before a newer version came
  approves nothing and says the plan changed. Any new version after an
  approval, the agent's or the person's, waits for its own.
- **Until the latest version is approved, a call runs only if it reads,
  searches or asks** (`look`, `search` and `people` kinds, ADR 0060).
  Changes, commands, the web, and a tool no one gave a kind are refused
  with a word on why. `before_tool` now receives the call's `kind`: the
  one a Luau plugin declares for its tool, else heiko's own.
- **Approving sends the run on** with the approved version's text, so
  the agent carries out exactly that version, the person's own included.
- **Turn off** frees every call at once.
- **Where it shows:** a banner over the chat (the plan, Approve, Edit,
  Turn off), the inspector's Plan section with every version kept, the
  run's row, and the inbox, whose card answers with Approve.
- `heiko.cmd.interface("draft", { id, text })` puts text in one of a
  plugin's inputs: Edit opens the editor on the plan's latest text.

## Alternatives considered

- **Approval by message ("yes, go").** Not bound to a version, and the
  agent would have to judge it.
- **Plan first for every run.** Most runs are small; the person asked
  for it as an option.
- **Allowing commands before approval.** A command can change anything;
  read-only command detection would be a heuristic.

## Consequences

- The state machine is tested on hegel (`tests/machine.luau`): calls are
  free exactly when plan first is off or the latest version is the one
  approved.
- The demo has `plan-first`, `plan-first-drafting`, `plan-first-editing`,
  `plan-first-edited` and `plan-first-approved`.
