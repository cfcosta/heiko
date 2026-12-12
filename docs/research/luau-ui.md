# A replaceable Luau interface for Heiko

Research proposal, 2026-12-12. The measurements use `b0dfd76304d6`.
The interface experiments ran outside the application checkout.
The [plugin authoring study](luau-plugin-authoring.md) and
[sync study](luau-ui-sync.md) give the revisions for their own probes.
The [implementation audit](luau-ui-audit.md) records the gaps found in the
first client builds and the evidence needed to change the default.
The [Rust simplification audit](luau-ui-simplification.md) identifies which
callers to retire, when to remove them and what must survive.

## What should be configurable?

Ship the default interface as a local Luau package. Let a person change one
component, add a page or replace the root. A different phone layout, a
keyboard-driven desktop, a new inbox grouping or a different review flow
should all be possible without recompiling Heiko. The acceptance test is a second
usable interface built with **the same public API as the bundled one**.

Keep three kinds of decisions separate.

| Owner                               | Decides                                                                                                            | Example                                                                |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------- |
| Luau package                        | Layout, navigation choices, visible actions, screens, copy, theme tokens, shortcuts, form transitions and overlays | Show a pending review in a tab or in a drawer                          |
| Rune and the local platform adapter | Layout measurement, hit testing, focus, IME, undo, accessibility, scrolling, native surfaces and OS operations     | Keep a composed character attached to the same editor as the tab moves |
| Workspace and host                  | Canonical route and history, shared drafts, persistence, sync, validation, authorization and effects               | Check the reviewed revision again before shipping                      |

This also lets a person change the interface independently of the agent's
tools and policy. A component can offer an operation that the host grants.
Installing the component grants no additional authority.

## What plugin authors use

Start with a contribution. A plugin can add a status line or settings
field, publish a page, replace a single component or supply the root.
Keep the same Luau helpers and test harness at each size. A layout author
can use an installed service without writing a host plugin. For example,
inside a task row the whole action binding is
`ui.button("Finish " .. task.title, tasks.finish(task))`.
The service supplies the type of `task`. The button describes a choice.
Drawing it twice must do nothing to the task.

The [authoring proposal](luau-plugin-authoring.md) follows this button
from a strict Luau file to a real Rune click and the stored result. Keep
three interfaces independently testable.

| Interface      | Author supplies                                                         | Heiko supplies                                                                |
| -------------- | ----------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| Contribution   | Stable ID, typed inputs, layout and optional local transitions          | Discovery, placement, base component, identity and failure isolation          |
| Service        | A bounded query or a command over a versioned data shape                | Generated client and provider types, scope, validation, delivery and outcomes |
| Native control | Semantic key, content, input or action binding and accessibility intent | Measurement, platform interaction, hit testing and routing to the owner       |

Publish the UI extension points with their context, result type and
cardinality. Start from [today's points](../../crates/heiko-ui-plugin/src/points.rs).
Keep ordered contributions such as project inbox items distinct from a
single selected replacement such as a composer. A root chooses where to
mount a contribution. It cannot inspect a child's private model, retarget
its buttons or inherit its permissions. An override can place the bundled
component using a typed base reference that bypasses override resolution.
Reject duplicate identities and recursive mounts during staging.

## Order of work

Each step can land separately. Keep the default unchanged through step 3.

| Step                          | Smallest change                                                                                                                                               | Exit test                                                                                                                                                          |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 1. Separate the frame         | Split `shell::view` and `handle_key`. Keep Rust composition, element keys and shortcuts. Add a per-window choice of root to `RuneScreenRunner`.               | Run navigation, search, setup, phone preview, resize and paste tests unchanged. Fail if a requested test root silently falls back.                                 |
| 2. Share reads and actions    | Give both roots the full route, project list, sidebar rows and the same navigation handlers. Keep `ShellRoute` inside the legacy adapter.                     | Round-trip all 124 fixtures plus generated route combinations. Compare full workspace state and emitted events after each action.                                  |
| 3. Load a second root         | Ship an opt-in Luau navigation bar around the native body. Give an external package the same types, loader and preview. Test the minimal VM on Android early. | Swap layouts mid-composition, reject a bad package, recover offline and change Luau without rebuilding Rust. Run the same click test with two independent layouts. |
| 4. Move one complete workflow | Add correlated effects and keyed inputs. Port New Agent with its demo fixture, then Issues editing and MCP settings.                                          | Two pending forms, reversed replies, rejected writes, edits after Submit, retry, navigation away and reconnect all preserve the right draft and target.            |
| 5. Migrate by capability      | Move shell navigation, search, overlays, settings, setup and pairing. Then inbox, runs, workspace, review, chat, composer and inspector.                      | Each migration deletes a Rust composition path. Test scrolling, selection, accessibility, IME, remote content and stale revision rejection.                        |
| 6. Retire the adapter         | Remove whole-screen mounts, duplicate shell projections and the old composition path. Bundle the Luau default and recovery entry point.                       | A second package supplies the root, a custom page and a replacement composer without private calls or recompiling Rust.                                            |

The existing [Luau UI suite](../../tests/ui/README.md) passed 346 tests
with 417 generated cases at the investigated revision. Run those journeys
and the [transition scan](../../crates/heiko-plugin/examples/ui_transitions.rs)
against both roots while they coexist. Compare semantic actions,
destinations, drafts and effect counts. Keep layout assertions specific
to each design.
Reuse [workspace intents](../../crates/heiko-ui-state/src/project_workspace.rs),
[launch tracking](../../crates/heiko-ui-state/src/launch.rs) and
[shipping checks](../../crates/heiko-ui-state/src/ship.rs) behind the new
interface. Their invariants should hold for every package.

## The smallest useful cut

[The shell](../../crates/heiko-ui-rune/src/shell.rs) already has one `view`
used by [desktop](../../crates/heiko/src/main.rs),
[phone](../../crates/heiko-phone/src/rune_phone.rs) and
[headless Rune](../../crates/heiko-ui-rune/src/screen_runner.rs). It chooses
setup, phone or desktop, composes navigation, and also applies native insets,
titlebar, paste routing, modals and phone preview. Keep that entry point.
Split it into a native frame and a replaceable function that returns a plan
for the contents. Select the function per window, including in tests. Have
Rune route native editing and reserved system keys first, then dispatch
the active package's shortcuts through the same intents as clicks.

Start with one temporary mount for the current
[`screens::render_screen`](../../crates/heiko-ui-rune/src/screens.rs).
The existing Rust composition should be the first caller. Extract the
sidebar, inspector, tabs and overlays only as the next caller needs them.
Keep setup's special framing intact during the split. Give each temporary
mount a deletion condition. A permanent `ui.issues_screen()` would still
require rebuilding Rust to change how someone edits an issue.

**Feasibility check.** A separate headless experiment used the existing
`heiko.ui.button`, [`Node`](../../crates/heiko-ui-plugin/src/tree.rs) and
[`Draw`](../../crates/heiko-ui-tree-rune/src/render.rs). Two small Luau
files placed real navigation controls above or below the mounted run screen.
At 390, 719, 720, 960, 1099, 1100 and 1440 px, both swap directions passed.
The test opened a run by clicking, typed `ab`, started Japanese preedit,
replaced Luau, then committed `日本` into the same field without refocusing.
The route stayed put, the swap emitted no workspace events, Back restored
the inbox, and switching projects and reopening worked. Reloading the same
file tripped the position assertion. This exercises a single headless Rune
window with synthetic input and demo data. It bypasses the production frame,
package loader and transport.

## One versioned client contract

Use this contract inside the client runtime. A simple page needs only
its metadata and body. `tasks.list():each(renderRow)` declares a query at
construction time. The SDK supplies `select`, runs `renderRow` on each
read-only snapshot row during `view` and supplies `update` for bound
actions. The row callback stays in the local VM. The plan contains only
data and opaque handles. More complex components can implement these
steps directly with the same queries, controls and actions.

Make the contract independent of Rune, the VM and the host plugin registry.
Define plain tagged types for the first two roots, using existing values
from [`heiko-ui-data`](../../crates/heiko-ui-data/src/lib.rs). When adding
the VM, extract those types into a small protocol crate and generate Luau
declarations and fixtures from it. A separate client adapter can depend
on the protocol and `mlua` without the plugin host. Keep
[plugin wire formats](../../crates/heiko-ui-plugin/src/wire.rs) behind a
Rune adapter. `heiko-ui-state` supplies the snapshots and handles
intents. A client VM implements the following component contract. Rune
draws the last valid plan and forwards input. Neither the VM nor a callback
needs a reference to `RuneShellState`, a workspace lock or a host handle.

```luau
export type Component = {
    init: (props: Props) -> Model,
    select: (model: Model, props: Props) -> {Query},
    update: (model: Model, event: Event, inputs: Inputs) -> (Model, {Intent}),
    view: (model: Model, inputs: Inputs) -> Plan,
}
```

For example, in version 1 a sidebar declares
`Runs { project, cursor, limit }`, receives `{ revision, rows, nextCursor }`
and draws a keyed row for each run. A click emits a local
`Activate { key }`. The package returns a `Navigate` intent with the route
`{ tag = "run", id = row.id }`. Rust checks that the run is still accessible
in the active project. The next projection contains the actual route.
Changing a label, moving the row or binding a key changes only Luau.

1. **Read.** `select` names bounded data needs such as project summaries,
   one issue or a transcript range. The adapter takes a consistent snapshot
   from [`HeadlessWorkspace`](../../crates/heiko-ui-state/src/workspace/headless.rs),
   drops the lock, then invokes Luau. Include viewport, insets, available
   capabilities, connection state and per-query revisions. Resolve misses
   outside rendering, deduplicate them and deliver changes as events. A
   changed transcript should invalidate its subscribers only.
2. **Draw.** `view` is deterministic and produces keyed data. Rendering the
   same inputs twice must enqueue zero work. Reuse the existing tree pieces.
   Add keyed layout, focus scopes, overlays and virtual rows where needed.
   Native surfaces take scoped handles, for example an editor binding or
   a diff for a specific file revision. Luau chooses where they appear.
   Workspace's [Open terminal](https://github.com/cfcosta/heiko/issues/304)
   asks the desktop host to launch an external application.
   Keep host plugin subtrees under their original action owner.
3. **Act.** A button, shortcut, accessibility action or host result becomes
   an event for the mounted instance. Only `update` returns intents. Validate
   the result before publishing the model or executing intents. Route
   `Navigate(Route)`, `Back`, `SelectProject(id)` and `SwitchTab(tab)` through
   the same handlers for both shells. A binding selects exactly one path.
   A direct command goes through the SDK's update handler. A local event
   goes to the author's update handler, which decides whether to submit.
   Recheck scope and current state at dispatch.
4. **Return.** The dispatcher binds the window, component instance, generation,
   entity and attempt to each accepted operation. The client cannot choose
   another owner's identity. Return rejection immediately or a correlated
   result later. A result may arrive before or after the updated workspace
   data. Local navigation needs no network round trip.

The model contains ephemeral presentation state, such as which popover is
open. Native fields own selection and preedit. Bind committed text to an
explicitly local or shared draft key. Keep secret values out of snapshots,
logs and replicated state. Preserve the [draft synchronization tests](../../crates/heiko-ui-rune/tests/draft_sync.rs).
Use stable component and entity keys independent of position. Reordering
siblings must preserve focus, scroll anchors and action targets. Disallow
duplicate keys in a scope. Keep control identity separate from the lifetime
of its binding. A row can keep focus when it moves while a click captured
against its old revision expires. Invalidate unconsumed bindings on
replacement or unmount. An already submitted operation retains its frozen
target and the [durable lifecycle](luau-ui-sync.md#proposed-lifecycle).
Dispatch the same binding for a shortcut, an accessibility action and a
pointer activation.

### Three constraints on the representation

- **Full routes.** Encode every [`Route`](../../crates/heiko-ui-state/src/route.rs)
  field as a tagged value. Resolve setup plugin IDs against known entries.
  A full route passed through [`project_route` and back](../../crates/heiko-ui-rune/src/bridge.rs)
  changed in **39 of 124** demo fixtures. These comprised 15 plugin pages
  with parameters, 12 setup steps, 6 inbox selections or modes, 5 pairing
  steps and 1 Issues view. This measures information lost by the conversion.
  The live workspace also uses the full route directly. A separate tagged
  encoding passed each route through Luau and back inside a navigation
  intent. It preserved all 124 fixture routes and 21 additional cases,
  rejecting four malformed or unknown variants. Keep a generated round-trip
  test plus actual Back journeys with filters and project parameters. Reserve a
  namespaced page address for package-defined screens to avoid one Rust
  variant per new page.
- **Small projections.** `project_workspace_into_shell` populates
  [`RunSummary`](../../crates/heiko-ui-rune/src/state.rs) with a transcript.
  For 100 synthetic runs of 100 messages of 512 bytes each, projecting
  and converting those summaries into Luau took about 10–12 ms per call
  here. Six sidebar fields took about 0.1 ms. Equivalent JSON sizes were
  5,743,181 and 11,781 bytes. These are release-build medians over 21 timed
  calls from prebuilt summaries, excluding GC before each call, rendering
  and transport. Read the smaller fields directly from the workspace.
  Slicing after building every transcript still pays the projection cost.
- **Explicit limits.** The [value converter](../../crates/heiko-luau/src/value.rs)
  rounded numeric `9007199254740993` down by one. Use strings for opaque IDs,
  revisions and exact 64-bit values. A 201-child stack presented 200 rows
  under the existing limit. Keep bounds on depth, expansion and bytes.
  Page or virtualize long lists and report invalid plans visibly. Positional
  paths in `Draw::children` need semantic keys before dynamic reordering.

## Prove the effect contract with New Agent

[ADR 0071](../decisions/0071-agents-ui-and-orchestration-in-luau.md)
already calls for moving Agents UI. It exercises a failure that a read-only
example cannot expose. [`new_agent`](../../crates/plugins/heiko-agents/src/ui/page.rs)
tries to open the conversation and reset the form during drawing.
`plugin_page_screen` discards the requests collected by
[`with_plugin`](../../crates/heiko-ui-rune/src/plugins.rs) on that path
([#165](https://github.com/cfcosta/heiko/issues/165)). Executing all such
requests on every frame would make a redraw capable of repeating an action.

- Factor the pure `ui` helpers and [`heiko.machine`](../../crates/plugins/heiko-luau-plugins/src/heiko.luau)
  out of the module that also installs the actor and host libraries. Model
  editing, pending, rejected and completed in Luau. Submit captures the
  draft revision. A repeated Submit while pending produces no second write.
- Assign a request token at dispatch, before queueing. Replace the queue scan
  in `dispatch_tracked_plugin_action` and the corresponding logic in
  [`save_issue_edit`](../../crates/heiko-ui-rune/src/issues_screen.rs).
  [The driver](../../crates/heiko-ui/src/host/driver.rs) can emit a
  `PluginReply` with payload and phone `asker`, followed by
  `PluginActionFinished` with request ID and optional error. Only the latter
  has the form's request ID. Carry it with the payload too, or return a
  single typed result from the adapter before concurrent commands fan out.
  Never match a response by plugin, display name or queue position.
- Keep [`cmd.agents.act`](../../crates/plugins/heiko-luau-plugins-host/src/agents_bridge.rs)
  on the authorized host side. [Create](../../crates/plugins/heiko-agents/src/agents.rs)
  returns a repository. Join that successful result to the corresponding
  visible chat in the workspace, in either order. Open once and clear only
  the submitted revision if the same form is still current. Preserve later
  edits, ignore stale replies, and allow retry after rejection. Leaving
  detaches the form. It cannot undo a committed operation. Reconcile an
  unknown outcome before retrying a write. Request correlation alone gives
  no guarantee against duplicate execution.
- Expose one consistent view of pending reads and writes. Today fetched pages
  can queue reads during drawing. [The demo harness](../../crates/heiko-demo/src/screen_harness.rs)
  can inspect the queue before `take_workspace_events` appends those reads
  ([#166](https://github.com/cfcosta/heiko/issues/166)). The scripted host
  and production driver should see identical pending work.

A standalone `heiko.machine` example matched a separate Rust model on all
59,049 sequences consisting of Submit and five deliveries from nine choices
including retries, edits, leaving, stale results and chat availability.
Removing the token check made a stale error cancel an active submission.
The broker and availability events were simulated. A real host round trip
remains the gate for moving this form.

## Where the package runs

The companion [Luau UI and sync proposal](luau-ui-sync.md) follows an offline
edit through a package upgrade, a host restart and a lost reply.

Run a small, restricted Luau VM on each client, including the phone. The
bundled interface must work before setup, during pairing and offline. Keep
remote plugins on the computer. The existing
[`fetched_page`](../../crates/plugins/heiko-luau-plugins/src/ui/pages.rs)
path waits for host-built data. Using that path for the entire root would
make basic interactions depend on connection state.

**Android cost.** The current phone has no `mlua` dependency. Adding
`mlua` with Luau introduced 4 new normal dependency name/version pairs
for `aarch64-linux-android`. Adding `heiko-luau` introduced 33,
and `heiko-luau-plugins-host` introduced 122. In two release builds with
NDK 29 and API 31, the stripped `libheiko_phone.so` grew from 55,751,888
to 57,133,328 bytes with a minimal exported Luau layout function. The
additional 1.32 MiB includes the VM. It now links `libc++_shared.so`,
already included by the [phone package](../../nix/heiko-phone.nix).
Measure the full APK, startup, memory and frame time on a device separately.

**Remote views.** The desktop demo at phone width installs a plugin registry.
A separate process without that registry cached an injected Agents
`Built::Page` yet drew “Plugin 'heiko-agents' is not installed.”
The page renderer consulted the registry.
In the other direction, [`MirrorReactor::push_views_reply`](../../crates/heiko-ui/src/mirror.rs)
answered that page request with `Built::Nothing`, even with Agents installed.
These are two independent headless observations. A device test is still
needed.

Clarify [proposed ADR 0046](../decisions/0046-the-phone-draws-what-the-computer-builds.md)
before committing to the mobile runtime. Keep local UI code a device-approved
installation. Treat a remote tree as data with scoped action handles.
Exercise request, cache, render, click, result and reconnect with a real
mirror and a client without a host registry. For migrated features, prefer
typed data and local rendering. Keep the remote tree adapter for existing
plugin contributions. A data-only phone can instead consume prebuilt plans
but would have limited offline behavior for custom workflows.

### Package rules

- Load a bundled root before host plugins start. Resolve a component by
  explicit user override, selected package, then bundled default **for
  unspecified components**. Provide a typed [base mount](luau-plugin-authoring.md#wrap-a-component)
  so an override can wrap one component. Keep this separate from
  [host service selection](../../crates/heiko-ui-plugin/src/slots.rs). Preserve
  [ADR 0066](../decisions/0066-built-in-luau-plugins-can-be-forked-and-disabled.md)
  approval and failure semantics. Show invalid overrides explicitly, with
  a way to revert. Loading the recovery UI must never re-enable a disabled
  plugin or grant new permissions.
- Version the package API, declare required capabilities and generate
  Luau types and exhaustive coverage checks from the same definitions.
  Follow the [plugin parity checks](../../crates/plugins/heiko-luau-plugins-host/src/parity.rs).
  Reject incompatible versions, unknown effects and invalid bindings
  before activation. Keep Rust validation for every intent, including
  native file access and revision-bound shipping. Reserve a trusted
  platform surface for grants and secret entry. Let Luau choose when to
  ask, with the final grant always made through that surface.
- Share the value codec and pure helpers. Pulling in
  [the full engine](../../crates/heiko-luau/Cargo.toml) would also pull
  codemode and decision services into the client. Restrict imports to the
  approved bundle. Bound instructions, elapsed time, memory and output.
  Evaluate a candidate against a snapshot with effects disabled. Keep the
  current version if a new candidate fails. Provide a startup override
  to restore the bundled UI. Preserve compatible keyed state and never
  replay pending writes on reload.
- Ship the default UI as its own filtered source bundle, following the
  [Nix plugin bundle](../../flake.nix). Extend the
  [cache check](../../scripts/check-package-cache.sh) to prove a UI edit
  changes the joined app while reusing the Rust units. Include the default
  bundle in the phone package and test startup with no computer connected.
