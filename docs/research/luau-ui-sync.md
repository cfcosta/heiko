# How a local Luau interface works with Heiko sync

Research proposal, 2026-12-12. The experiments used `0e72a4fccb09` in
disposable checkouts. The package loader, service contract and durable
results described here are proposals.

**Run the UI on every device. Give the computer authority over the work.**
A phone can have its own navigation, issue editor and shortcuts. It can
also follow the desktop's chosen UI package. Both interfaces can work on
the same issue, even when they use different Luau code.

Consider editing an issue on a train. The phone opens the cached issue,
validates a title and saves the draft locally. Pressing Save queues exactly
what the person submitted. While the phone is offline, the desktop gets a
new UI and someone changes the issue. On reconnect the computer checks the
revision the person edited. The phone can show both titles and offer a
choice. Installing the new UI never turns that old Save into a new one.

## What a package author writes

Use one package with separate roles. Keep modules side by side in `src/`.
The [authoring proposal](luau-plugin-authoring.md) describes the opt-in
manifest, generated types, isolated imports and the headless test API.
A layout can depend on a published service without installing its host
code on the device.

| File                | Example responsibility                                               | Where it runs                                                     |
| ------------------- | -------------------------------------------------------------------- | ----------------------------------------------------------------- |
| `src/client.luau`   | Layout, editor transitions and result handling                       | Restricted Luau on desktop, phone and headless Rune               |
| `src/contract.luau` | A provider declares issue shapes, operations and their policies once | Read as data by the package tools and runtime                     |
| `src/graph.luau`    | Pure traversal and formatting                                        | Imported by either side, with access limited to the shared subset |
| `src/plugin.luau`   | Publish issue data, check domain rules and update the store          | Computer's existing plugin actor with its granted capabilities    |

Keep the [client component contract](luau-ui.md#one-versioned-client-contract).
`init` restores presentation state. `select` describes bounded reads.
`view` builds a keyed plan. `update` handles input and can request effects.
Use the same service interface for local desktop calls and remote phone
calls. The desktop can dispatch in process. It still passes through the
same authorization, validation and outcome tracking as the phone.
Reads are served from a local snapshot, with explicit loading, stale,
unavailable and denied states. The adapter handles subscriptions, retries
and invalidation outside drawing. A frame, focus change or keystroke
requires zero network round trips.

For example, when editing begins, bind the form to the issue snapshot
the person saw. Keep that base across refreshes, even when a newer title
is visible elsewhere. A custom `update` handler could submit Save with
the original base and the current input.

```luau
local rename = heiko.services.issues.rename(edit.base, { title = inputs.title.text })
return model, { heiko.ui.submit(rename) }
```

`rename` builds an inert binding. Submitting asks the adapter to validate
it and freeze the operation. A direct button binding uses the same path.
The adapter resolves the installed provider, service version, project,
issue ID and original revision from the binding and its scope. It adds
the operation ID, authenticated origin and submitted draft versions.
Only this resulting data can cross the connection. After a restart,
reconstruct the base from the stored edit session. If its identity or
revision is unavailable, keep the draft and require review.

This illustrative method would need a service implementation. Declare
input and output schemas, required grant, scope, revision rule and offline
policy in the provider contract. Generate Luau types and validate values
at both boundaries. Use opaque strings for IDs and revisions. A package
may define new methods over its existing authority without adding a Rust
enum variant for each screen. A new native capability still needs an
implementation and a grant.

## Confirm a row command in a client component

For a package that imports `tasks.finish`, the following component records
the confirmation locally. The native mount supplies `edits.task` when
dispatching a captured input event. It refers to the row snapshot the
person opened. A newer read can change the visible title while the Save
still uses the original base.

```luau
--!strict
local h = require("heiko")
local ui = h.ui

type Props = {}
type Inputs = { title: string, note: string }
type Model = { confirming: boolean, result: string }

local component: h.ClientComponent<Props, Inputs, Model> = {
    init = function()
        return { confirming = false, result = "" }
    end,
    view = function(model, inputs)
        if model.result ~= "" then
            return ui.text(model.result)
        end
        if model.confirming then
            return ui.button("Finish " .. inputs.title, ui.local_event("save"), "save")
        end
        return ui.button("Review " .. inputs.title, ui.local_event("review"), "review")
    end,
    update = function(model, event, inputs, edits)
        if event.kind == "service_outcome" then
            return { confirming = false, result = event.outcome.status }, nil
        end
        if event.name == "review" then
            return { confirming = true, result = "" }, nil
        end
        if event.name == "save" and model.confirming then
            local action = h.services.tasks.finish(assert(edits.task), { note = inputs.note })
            return { confirming = false, result = "waiting" }, { ui.submit(action) }
        end
        return model, nil
    end,
}
return component
```

The native adapter validates the next plan and the submitted action
before publishing them. Only a terminal answer for the same request
reaches the update handler as a service outcome.

Luau can run loops, import modules and use [`heiko.machine`](../../crates/plugins/heiko-luau-plugins/src/heiko.luau)
for the complete interaction. A client helper could offer `await` syntax
while mounted. Anything that must survive process death needs an explicit
durable step and a way to resume by ID. The existing
[actor and journal](../decisions/0056-luau-plugins-are-elm-over-coroutines.md)
stay with the host. A workflow that must keep going after the phone
closes belongs there. Never transfer a coroutine, closure or VM heap.

## What crosses the connection

Keep [ADR 0072's three classes](../decisions/0072-delta-crdt-and-blake3-merkle-sync.md).
Declare ownership per field. Serializing a Luau model as one JSON value
would give navigation, drafts and pending operations the same conflict rule.

| Data                                                                        | Owner and delivery                                                         | Offline behavior                                                    |
| --------------------------------------------------------------------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Route, focus, IME, scroll, popovers, local layout overrides                 | Local window or device                                                     | Fully interactive                                                   |
| Shared form session, committed draft text, individual shared settings       | Class A. Devices edit and merge via the existing CRDT                      | Edit locally and reconcile on reconnect                             |
| Runs, issues, available actions, agent summaries, active release descriptor | Class B. Host publishes versioned read models, clients cache them          | Show the last known data with freshness and missing-data indicators |
| Save, start a run, create an agent                                          | Class C. Durable request with a stable operation ID and a separate outcome | Queue only operations the service explicitly supports offline       |
| Approved source and assets                                                  | Device cache fetched by digest from a published release                    | Use the complete installed version                                  |
| Grants, secrets and service credentials                                     | Trusted device or host storage                                             | No authority transfer through a synced preference                   |

Give shared fields a stable service or workflow namespace, independent
of the selected UI package. Allow private package state in a separate
namespace. Never let a package name another owner's keys directly. A
phone choosing a different root should still open the same shared edit.

### A real screen that needs a different read model

The [Issues graph](../../plugins/heiko-issues/src/views.luau) starts by
calling `issues.all(heiko.store)`. The phone already has a project
[`IssueBook`](../../crates/heiko-ui-plugin/src/points.rs). It lacks
the issue type and original parent links the graph needs.

I ran the existing `issues.book` and `graph_view` on a fixture with an
epic, two children and a dependency. Indexing the three book rows by ID
produced “No epics”. I added a projection keyed by issue ID with just
`type`, `title`, stored `column` and `links`. After dropping the live
catalog update, the real Merkle exchange repaired the fixture. A separate
offline Luau VM using only that projection, the existing graph functions
and UI helpers returned exactly the reference plan, including the two
nodes and edge. The experiment compared plan values before Rune drawing.

Extract the pure function and expose a bounded `issues.graph@1` query.
Return a complete graph for the selected epic or indicate missing data.
Do the same inventory for every screen that reads a store or host service.
For large views use scoped, paged queries and consistent revision tokens.
Keep secret values and the raw store out of the UI.

### Sharing an editor across different layouts

[ADR 0079](../decisions/0079-the-person-edits-and-triages-issues-without-a-run.md)
shares an open issue form and both fields. Preserve that promise. One UI
can put the editor in a sheet and another inline. The
[current keys](../../crates/heiko-ui-rune/src/issue_controls.rs) include
the plugin and issue ID. Scope the new bindings to the paired host,
provider, project, entity, schema, edit session and field. Expose a typed
handle. Let Rust encode the storage key and choose the merge rule.

Experiments with [Class A](../../crates/heiko-ui-state/src/class_a.rs)
and [`DraftSlot`](../../crates/heiko-crdt/src/egwalker.rs) motivate four rules.

1. **Join an existing session when possible.** From a common `base`, two
   edits yielded `before base after`. Independently creating two drafts
   under one key picked the later creation. Give independent offline
   opens distinct IDs. If both appear later, offer both drafts for review.
2. **Save the version the person saw.** An unconditional clear hid a
   concurrent edit. Instead, record which version was saved and hide only
   that version. Recompute visibility on every merge. A prototype marker
   over the session key, draft epoch and causal frontier kept later edits
   in 12 deliveries, including an edit back to identical text. For a form
   cover every submitted field together. Retain recoverable text until
   old writers can no longer reintroduce changes. A display marker grants
   no authority and cannot prove a command succeeded.
3. **Give independent preferences independent keys.** Two edits to one
   settings object lost a field. Separate keys preserved both. Declare
   text, last-writer values and other supported merge types explicitly.
4. **Migrate into a new key when semantics change.** Replacing text at a
   `.draft` key with structured data stored the object, then `project_ui`
   overlaid the old text. Keep the old key readable. Record the version
   imported, handle an older writer returning, and surface any later
   divergent text for recovery. Installing a UI alone must never rewrite
   shared data.

## Installing and changing code

Ship a bundled root for startup, pairing and recovery. Per device, choose
the bundle, pin an approved package or follow a published release. A
person editing Luau can preview locally, then publish a complete tested
revision. A draft source edit never activates itself on other devices.

1. The host advertises a small descriptor for the **active** UI release.
   Include the package ID, monotonic publication generation, content
   digest, client API range, required service schemas and grants. Use
   the [registry's active selection](../../crates/plugins/heiko-luau-plugins-host/src/registry.rs)
   after approval and testing. A trunk candidate or a private run
   workspace can differ from that selection.
2. Fetch missing files by hash from that published release. Cover the
   client manifest, resolved contract versions and shapes, client entry,
   every transitive UI import and asset with one digest. Compile source
   locally. Exclude host implementations, tests, credentials and
   arbitrary filesystem paths. The current
   [plugin folder digest](../../crates/plugins/heiko-luau-plugins-host/src/runtime.rs)
   includes tests and README content and serves a different purpose.
3. Verify content, compatibility and local consent separately. Pairing
   alone grants no permission to install code. Bind consent to the host,
   publisher, package and approved scope. Ask again for more authority.
   Restrict imports, data access, time, memory and output. Keep permission
   prompts, recovery and secret entry under trusted platform control.
4. Stage in a fresh VM. Run an effect-free first render. Atomically switch
   the active pointer only after the files are durable. Keep the prior
   approved version if allowed, show failures and provide recovery.
   Ignore obsolete announcements. An intentional rollback publishes a
   newer generation pointing at older content. Invalidate callbacks on
   replacement. Rebind compatible fields and pending work by stable ID.
5. Apply a disable or revocation as soon as learned. A disconnected phone
   cannot learn a remote revocation immediately. Check authority again at
   service execution. Isolate approvals, cached data and attempts by host.
   On a host change, honor [outbox discard semantics](../decisions/0081-the-phone-shows-its-outbox.md)
   and prevent any old command, lookup or override reaching the new host.

**Compatibility.** The [catalog](../../crates/heiko-ui-state/src/class_b.rs)
is one Merkle leaf. A small experimental descriptor in `plugin_data`
survived dropped delivery, Merkle repair and cache restore. A simulated
new top-level `Catalog` field was discarded by today's typed reader,
which rebuilt a different root. Keep source bytes out of that leaf.
Start with a reserved, host-owned announcement and opt-in, targeted reads
for immutable files. Keep the source cache separate from `replica.cbor`.

Version the app wire, UI API, service schemas and stored fields independently.
[ServerCore](../../crates/heiko-remote/src/server_core.rs) running v4
refused v3 and v5. Negotiate an extension before sending new commands or
replies. For peers without it, keep existing paths and mark new services
unavailable. A breaking protocol needs a coordinated rollout. Never
broadcast a new enum variant to a mixed fleet.

In a bounded model, all 40,320 permutations of two notices, three files,
a damaged copy, consent and restart passed. The model used the real
[`MerkleMap`](../../crates/heiko-crdt/src/merkle.rs), simulated transfers
and CBOR restore. Changing one import changed the rendered layout and
digest while the entry source stayed identical. A digest identifies
content. It cannot establish permission to run it.

## A durable answer to Save

The [phone outbox](../../crates/heiko-remote/src/outbox.rs) already keeps
a delivery ID, the dot, across retries. Two visually different Luau
editors produced the same versioned rename intent. The real
[remote machine](../../crates/heiko-ui-state/src/remote/machine.rs)
preserved its bytes, target, revision string `9007199254740993` and dot
through a restart and a changed host catalog. That proves delivery identity.
The [sync harness](../../crates/heiko-ui/tests/sync_seam_model.rs) models
committed dots. It does not execute a plugin write for that event.

I tested the [host driver](../../crates/heiko-ui/src/host/driver.rs)
separately. For a missing provider, `PluginAct` confirmed acceptance
before the spawned job ran. The job later rejected it. The
[bridge](../../crates/plugins/heiko-phones/src/bridge.rs) uses that
callback to request an acknowledgement. `PluginCall` reached an empty
driver arm and confirmed too. A new UI needs a real dispatch path.

For a successful action the driver can emit a transient `PluginReply`
with data and a separate `PluginActionFinished` with request ID and
optional error. Injecting that pair through the
[mirror](../../crates/heiko-ui/src/mirror.rs) gave the following results.
Every case ended with an empty outbox and converged workspace.

| Connection when the pair was sent | Payload delivered | Completion delivered |
| --------------------------------- | ----------------- | -------------------- |
| Online                            | Yes               | Yes                  |
| Briefly offline, replay available | No                | Yes                  |
| Offline past the replay window    | No                | No                   |
| Offline through host restart      | No                | No                   |

### Proposed lifecycle

Expose the following states through the SDK. A package can customize
the presentation without implementing a second delivery protocol.

| Observation                                  | What the author can show                | What the adapter must preserve              |
| -------------------------------------------- | --------------------------------------- | ------------------------------------------- |
| Offline and the method requires a connection | Connect to save                         | Draft and base, no submission               |
| Persisted locally, delivery unconfirmed      | Queued, with a way to inspect it        | Original operation and submitted versions   |
| Delivery confirmed, outcome unknown          | Waiting for the computer                | Pending record and status lookup            |
| Applied, read model behind                   | Saved, refreshing                       | Result and target revision, no second write |
| Conflict, denied, invalid or incompatible    | Reason and the relevant recovery choice | Draft, base and submitted values for review |
| Outcome cannot be recovered                  | Needs review                            | Original operation ID for reconciliation    |

Only an applied result can retire the submitted draft versions. A queued
operation is still pending after an acknowledgement. The same state must
be available to a newly installed layout through the authorized workflow
even though only the originating instance may run its completion handler.

1. **Submit.** The native adapter creates a stable operation ID, following
   [launch tracking](../../crates/heiko-ui-state/src/launch.rs). Freeze the
   provider, method version, project, target, base revision, validated
   arguments and submitted field versions. Persist the pending record and
   outbox entry together before sending. The record must outlive transport
   acknowledgement. Avoid dependencies on the order of Class A and C.
   Never read “the current draft” on arrival.
2. **Accept.** Carry authenticated device identity and delivery dot from
   the bridge through the mirror to the dispatcher. Scope the ID to the
   host and authenticated origin. Bind it to a canonical payload hash.
   A reconnect must retain the same origin. Never use the draft writer
   ID, which [changes on reload](../../crates/heiko-ui-state/src/class_b.rs),
   or trust a device ID supplied by Luau. Persist the request or
   a terminal refusal before confirming delivery. Repeated delivery finds
   the same record. Reusing the ID with different arguments fails. A
   failed persistence attempt remains retryable. A semantic rejection
   frees the queue and has a retrievable reason.
3. **Execute.** Recheck provider identity, grants, method version, target
   and revision inside the write boundary. A newer service may still
   implement v1. Otherwise return an explicit incompatibility and preserve
   the draft. Never reinterpret a queued v1 call using v2 defaults.
   [`issues.update`](../../plugins/heiko-issues/src/issues.luau) accepted
   a title with an extra stale `expected` field in the probe. The existing
   [transaction retry](../../plugins/heiko-issues/src/plugin.luau) guards
   concurrent store access. It needs an explicit comparison with the
   version the person edited.
4. **Record.** Commit local changes and the outcome atomically. Keep
   operation metadata protected from ordinary plugin writes. For external
   work use a downstream idempotency key or query the actual resource
   before repeating anything. If the outcome cannot be established, show
   “Needs review” and offer reconciliation. Require connectivity and
   trusted confirmation for sensitive or irreversible operations.
5. **Recover.** Send a targeted notification. On startup, reconnect or
   timeout, look up unresolved IDs through an authorized, repeatable read.
   Keep private answers out of the shared feed and catalog. Persist a
   terminal answer before acknowledging its consumption. Retain deduplication
   records past the retry horizon. Expired or unknown IDs require review.
   A status query never creates another write. Keep a stable status and
   resource reference readable even if only the older package understands
   the detailed result.
6. **Present.** Reconcile a result and a new entity revision in either order.
   A still-mounted form may react once. A different device, a replacement
   root or an unrelated window must never inherit a navigation callback.
   Keep a native pending-work list available even when a package is broken.
   Discard stops resending and cannot recall an in-flight operation.

### What worked in the experiment

A disposable adapter ran the real Luau issue update against a scoped
record. It committed the changed issue, revision and outcome in a single
[SQLite plugin store session](../../crates/plugins/heiko-luau-plugins-host/src/store.rs).
All 15 combinations of interrupted acceptance and execution using the
store's `Fuse` recovered one write and one result after reopening. Reusing
the ID with a changed body failed. Conflict, denial, invalid input and an
unsupported version remained terminal after reopening and retry.

Two simulated origins then submitted different titles using the same
local request ID and base revision. All six orderings of acceptance and
execution produced one edit and a distinct conflict. Deduplication alone
cannot arbitrate separate user actions. For a shared form that can create
only one resource, reserve the shared workflow step on the host before
starting it. Two intentional creations need distinct workflow IDs.

The combined test queued an offline Luau Save, restarted the host between
request storage and acknowledgement, delivered the duplicate, restarted
after commit, changed UI, lost a targeted result lookup and restarted the
phone. The next lookup recovered the answer with one revision increment.
The test supplied the status endpoint and a local pending file. Atomic
phone persistence, authenticated multi-device result isolation, external
effects, actual package transfer and Android process death remain unproven.

## Order of work

This is the order for proving sync. The local New Agent form can still
move earlier as described in the [UI migration](luau-ui.md).

1. Keep the [native frame split](luau-ui.md#the-smallest-useful-cut).
   Bundle a local Luau root and move the read-only Issues graph. Run the
   same package on desktop, headless Rune and a disconnected phone with
   no host registry. Verify equivalent graph plans and usable navigation.
2. Move a title edit end to end. Introduce scoped shared fields and the
   durable result path before generalizing writes. Run two different
   layouts against one host. Exercise simultaneous opens, a stale base,
   lost replies, a later edit, restart at every persistence boundary,
   revocation and a host switch. Assert both stored and visible values.
3. Add package distribution and test activation during editing. Run the
   same [UI journeys](../../tests/ui/README.md) against the bundled and
   custom packages. Add these events to the existing sync state machine.
   Assert independent counts of user submissions, effects and outcomes.
4. Use New Agent to test recovery across an external effect. Reconcile
   the created repository and visible chat by operation ID even when
   they arrive out of order. Keep automatic offline creation disabled
   until this works.

If adopted, amend the phone execution assumptions in
[proposed ADR 0046](../decisions/0046-the-phone-draws-what-the-computer-builds.md)
and ADR 0072. Keep existing remote trees as a compatibility path where
implemented. Preserve [ADR 0066](../decisions/0066-built-in-luau-plugins-can-be-forked-and-disabled.md)
override and disable semantics. The release test is a new, user-authored
workflow with client and host Luau modules, running across desktop and
phone without recompiling either application.
