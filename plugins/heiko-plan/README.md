# heiko-plan

A run plans first, and works once the person approves the plan (ADR
0085). `/plan <task>` turns plan first on for the run. Until the person
approves the latest version of the plan, the run may read, search and
ask; every other call is refused. The model proposes the plan with
`plan_propose` and ends its turn. The person approves that version,
writes their own in its place, or turns plan first off. An approval
names one version: a new version, the model's or the person's, waits for
its own. It is a Luau plugin heiko comes with, off until it is turned on
under Plugins.

## What it provides

| File                 | What it is                                                         |
| -------------------- | ------------------------------------------------------------------ |
| `src/plugin.luau`    | The tool, `/plan`, the gate, the person's actions and the view     |
| `src/plan.luau`      | The plan's machine, the gate's rule and the words the model reads  |
| `tests/machine.luau` | The machine on hegel against a model of which version is approved  |
| `tests/plugin.luau`  | The plugin in a run: the gate, proposals, approvals, edits, view   |
| `tests/ui.luau`      | The demo's plan screens, rendered, at a desktop's and phone's size |
| `fixtures/`          | What the demo shows of it, and what it declares                    |

## How it fits

The plan is the run's state, kept with the run in its store: `plan`
(the machine's state, with every version kept) and `editing` while the
person writes a version. `before_tool` reads the call's `kind`; while
the plan waits only `look`, `search` and `people` calls run. Approve
carries the version it was drawn for, and approving sends the run on
with that version's text.

## Testing

```sh
target/release/heiko-plugin test plugins/heiko-plan
target/release/heiko-plugin test plugins/heiko-plan --bless   # writes its fixtures anew
```
