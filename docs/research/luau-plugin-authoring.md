# Writing a Luau interface plugin

The starter, CLI help and examples below share the sources exercised by
the packaged SDK tests. See also the [UI architecture](luau-ui.md) and the
[sync protocol](luau-ui-sync.md).

A layout author should be able to change the page below, press a
button in preview and ship the change without opening a Rust file,
learning the transport or copying a provider's implementation.

Start with [a page](#a-page-in-one-file), [a status line](#add-a-status-line)
or [a wrapper](#wrap-a-component). Only the owner of a new feature needs
to [implement a service](#provide-a-service). All three use the same
[test harness](#test-the-interaction) and [edit loop](#the-edit-loop).

## A page in one file

Here is `src/client.luau` for a project checklist. The author has access
to a service called `tasks`.

```luau
--!strict
local heiko = require("heiko")
local ui = heiko.ui
local tasks = heiko.services.tasks

return ui.project_page {
    id = "tasks",
    title = "Checklist",
    body = tasks.list():each(function(task: index<heiko.ServiceRows, "tasks">)
        if task.done then
            return ui.text("Completed " .. task.title)
        end
        return ui.button("Finish " .. task.title, tasks.finish(task))
    end),
}
```

The row annotation uses the imported service's generated record type.
Completion offers
`title`, `done`, `id` and `revision`. `tasks.list()` declares a read.
`:each` gives each row a stable key. `tasks.finish(task)` describes an
action on that revision of that record. None of these calls sends a
message during rendering.

The page contributes its own navigation entry. A different root can put
it in a sidebar, a tab or search results. The default list renders separate loading, empty, stale, denied,
unavailable and error states. The native dispatcher suppresses repeat
activation while a command is pending.

### Use an existing service

A layout-only package needs the client entry and a manifest. Give it the
smallest interface it needs. A read-only variant could omit `finish`.

```toml
name = "garden"
version = "0.1.0"
description = "A checklist for this project."

[client]
api = 1

[client.imports]
tasks = { service = "fixture-tasks.tasks", version = 1, queries = ["list"], commands = ["finish"] }
```

`tasks` is a local alias. Resolve it against the published contract and
the person's selected provider. Use a pinned copy of the public schema
for offline editing, tests and completion. Never `require` another
plugin's implementation. An import requests access. The provider, project
and current grant still constrain every read and write. A missing required
service blocks that contribution with an explanation. An optional import
must handle absence explicitly. Changing providers rebinds future reads
and leaves accepted operations attached to their original provider.

## Run the published examples

`heiko-plugin examples` lists the exact sources shipped with the CLI and used
by the [example tests](../../crates/heiko-plugin/examples/client-sdk/).
Use `heiko-plugin examples external-layout` to print the starter page or
`heiko-plugin examples commands` to print the offline workflow.

The installed Nix CLI supplies the strict Luau analyzer. When running a
Cargo-built CLI directly, use the development shell or set
`HEIKO_LUAU_ANALYZE` to the absolute path of `luau-analyze`.

```sh
heiko-plugin new example-checklist --ui
cd example-checklist
heiko-plugin check .
heiko-plugin types .
heiko-plugin preview . --headless
heiko-plugin test . --filter "finish one checklist record" --jobs 1
```

Configure your editor to start `heiko-plugin editor .` over stdio in the
package folder. Definition links open the original package source or service
contract. The [editor setup](#edit-a-heiko-package-in-neovim) lists the
Neovim configuration.

A failing screen property can emit a `preview-reproduce` token and a Hegel
`reproduce` token. Keep the package and fixture at the revisions used to
generate them.

```sh
heiko-plugin preview . --reproduce "$PREVIEW_REPLAY"
heiko-plugin test . --reproduce "$HEGEL_REPLAY"
```

For a schema refresh, write the published provider into a neighboring folder
and resolve the lock against its contract.

```sh
mkdir -p ../fixture-tasks/src
heiko-plugin examples provider-manifest > ../fixture-tasks/heiko.toml
heiko-plugin examples contract > ../fixture-tasks/src/contract.luau
heiko-plugin examples provider > ../fixture-tasks/src/plugin.luau
heiko-plugin pin-client . --provider ../fixture-tasks --update
```

The [stateful edit](../../crates/heiko-plugin/examples/client-sdk/stateful-edit.luau)
example uses the native edit base and accepts a terminal outcome for the same
request. Its `tasks.finish` import declares an additional string argument
named `note`. The [component guide](luau-ui-sync.md#confirm-a-row-command-in-a-client-component)
shows the complete source and event lifecycle.

## Add a status line

A status line can use just the context of its extension point. This
illustrative `src/client.luau` needs no service import or host entry.
The callback renders from its run input and immutable package resources. Rune
can reuse the same result while the selected run, contribution and input stay
the same.

```luau
--!strict
local ui = require("heiko").ui

return ui.run_status {
    id = "linked-issue",
    render = function(run)
        if run.issue then
            return ui.status_line("Issue", run.issue)
        end
        return nil
    end,
}
```

Generate the available constructors from the
[extension points](../../crates/heiko-ui-plugin/src/points.rs) with a
documented input, output and placement rule for each. A client receives
only the allowed subset of the context. Keep today's plugin order for
additive contributions and existing first-match rules where applicable.
Use package ID and contribution ID to qualify routes, settings and keys.
Reject collisions within a package. An entry can return one contribution
or a dense list of up to 64 in placement order. All entries must validate
before the client publishes the package. The Luau entry is initialized
once in each activated VM.

Use `ui.contributions` to give a mixed list its generated `ClientEntry`
type. A composer wrapper can set `wraps` to the ID of another wrapper in
the same entry. A wrapper places its child by returning the supplied
`base` once. A cycle or a missing wrapper ID prevents activation.

```luau
--!strict
local ui = require("heiko").ui

return ui.contributions({
    ui.run_status {
        id = "linked-issue",
        render = function(run)
            if run.issue then
                return ui.status_line("Issue", run.issue)
            end
            return nil
        end,
    },
    ui.replace.composer {
        id = "review",
        wraps = "compact-label",
        render = function(props, base)
            if props.compact then return base end
            return ui.stack({ui.text("Review before sending"), base})
        end,
    },
    ui.replace.composer {
        id = "compact-label",
        render = function(props, base)
            if props.compact then return ui.row({ui.text("Message"), base}) end
            return base
        end,
    },
})
```

## Wrap a component

For example, add a reminder to the desktop composer while leaving the
compact layout alone. The wrapper needs no access to the draft.

```luau
--!strict
local ui = require("heiko").ui

return ui.replace.composer {
    id = "review-hint",
    render = function(props, base)
        if props.compact then
            return base
        end
        return ui.stack({ ui.text("Check the selected project before sending."), base })
    end,
}
```

Give the selected override typed props and a fixed set of events it can
send to its parent. `base` is an opaque mount for the bundled component.
Place it once to decorate the original, or omit it to replace the component.
Resolve it without invoking the override again. Keep the child's identity
when moving it into a stack. A replacement root can lay out other packages'
contributions using opaque mounts. Each child keeps its own permissions,
action handlers and failure boundary. An invalid optional child gets
a local diagnostic and recovery control. A broken root uses the
[package recovery rules](luau-ui.md#package-rules). Expose the same
public components, tokens and native controls to every root.

## Replace a window root

This root positions the active project page or the composer and ordered run
status rows. The native window retains their controls.

```luau
--!strict
local heiko = require("heiko")
local ui = heiko.ui

return ui.root {
    id = "window",
    render = function(window, nav, body, children)
        local items: {heiko.Piece} = { ui.button("Back", nav.back(), "back") }
        if children.page then
            table.insert(items, children.page)
        elseif children.composer then
            for _, slot in window.slots do
                local child = children[slot.name]
                if slot.point == "run_status" and child then
                    table.insert(items, child)
                end
            end
            table.insert(items, children.composer)
        else
            table.insert(items, body)
        end
        return ui.stack(items)
    end,
}
```

On desktop, `window.sidebar` provides the current project's navigation
rows, their selection and group state, and a bounded page for
`window.virtual_lists["desktop-sidebar"]`. Its `start` and `anchor_index`
are zero-based. To open a displayed row, bind
`nav.sidebar({ kind = "open", row = row.id })`. Use `"toggle_group"` for
a run with a group. Rune checks that the requested row still belongs to the
current sidebar before applying either action. Place the native brand and
project picker with `children["native/sidebar-brand"]` and
`children["native/project-picker"]`.

The bundled project picker selects the exact ID from
`window.navigation.projects` with `nav.project(id)`. The create-project
overlay uses the ID `"project-create"` and places
`children["native/project-create-name"]` inside its content. This editor
belongs to the window. `window.project_picker` reports validation and
connection status, and `nav.project_picker("submit")` submits the native
draft. The draft remains available after rejection or cancellation.

Use `ui.split(rail, content, width)` to place two panes side by side.
The default rail width is 244 logical pixels. Explicit widths can range
from 128 to 480 pixels and the renderer caps the rail at 45% of the
viewport width. Use `ui.with_header(header, content)` for a compact header
above a body that fills the remaining height.

In compact windows, `window.phone_navigation` describes the header
actions and selected tab. The bundled shell places the header with
`ui.with_header` and the tab bar with `ui.with_footer(content, footer)`.
Its drawer reads `window.phone_drawer` with the viewport key
`"phone-sidebar"`. A drawer overlay can name an `alternate_anchor` in
addition to its primary `anchor`, and Rune restores focus to the control
that opened it. The native frame applies safe insets and handles platform
Back before changing route history.

On the compact Runs and More routes, `window.phone_list` provides a
bounded page. Its lists use the viewport keys `"phone-runs"` and
`"phone-more"` respectively. Bind a visible row with
`nav.phone_list({ kind = "open", row = row.id })`. The native window
rechecks the row's current project and route before opening it and keeps
the list's scroll position when Back returns to it.

For large collections in a window body, use
`ui.virtual_list(source, window.virtual_lists[source.key])`. Give the list a
stable window-local `key`, its total `count`, a collection `revision`, and
an optional fixed `row_height` in logical pixels. The default height is 48.
Implement `read_rows(start, length)` to fetch exactly that zero-based slice,
which includes bounded overscan. Return `{ revision = revision, rows = rows }`,
where each row has a stable `id` and a `content` piece. Reuse local button
keys across rows. The client scopes each button to the list and row ID.

Implement `locate(id)` to return the row’s zero-based index in the current
snapshot, or `nil` for a deleted item. The client uses this lookup to keep the
reader’s position when rows are inserted or reordered. Change `revision` when
the collection changes. Results from another revision cannot supply live row
controls. Read from the source inside `read_rows`, so opening or scrolling
the list only reads the requested slice.

When the native window authorizes credential entry, `window.secret_entry`
reports its display target and phase. A root can use
`navigation.secret_entry("request")` to open the trusted prompt or
`navigation.secret_entry("cancel")` to cancel an offer. The native prompt
owns the editor and confirms the displayed target. Luau receives the status
after the prompt closes.

On the MCP servers page, `window.mcp_summary` provides the selected scope,
its revision, and server names, connection states, origins and tool counts.
It distinguishes loading, denied, empty, and cached results. A scope with
more than 128 configured or pending servers reports `too_many_servers`.
The bundled root uses this projection for the overview and links to the
desktop's native management page when `can_manage` is true.

## Provide a service

If the plugin owns the checklist, use `name = "fixture-tasks"`, keep
`[client]` for its page, omit the self-import and add
`contract = "src/contract.luau"` at the **top level** of `heiko.toml`.
A provider with no UI can omit `[client]`. Export names are local aliases
within the same package. Export names that cannot serve as Luau identifiers
need an explicit self-import with a valid alias. The same `client.luau`
works in either package.

### Declare the shape once

Use a literal table in `src/contract.luau`. Read it as data without
running plugin code. Validate names, field types, bounds and policies
before generating the client, provider and test interfaces.

```luau
return {
    tasks = {
        version = 1,
        scope = "project",
        row = { title = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row" } },
    },
}
```

The service name is `fixture-tasks.tasks`. Its contract version, package
release and client API are independent. A record includes an opaque
string ID and revision supplied by the provider. A row command compares
the submitted revision by default. Queries are read-only. The default
command policy requires a connection. `offline = "queue"` is available
only when the provider can implement the
[durable execution rules](luau-ui-sync.md#proposed-lifecycle). Reject an
unsupported policy at registration. Scope grants to the service and
method. A provider may require stronger grants or trusted confirmation.
Adding a method to a service must never widen an existing import. Pin
the exact shape of each imported operation. A change to its required
fields, meaning, authority or offline policy needs a new version. Show
the affected importers when comparing contracts during development.

### Implement the domain change

For a small collection in the project store, `src/plugin.luau` can use
a records adapter. The author owns the storage namespace and decides
what finishing a task means.

```luau
--!strict
local heiko = require("heiko")

return heiko.plugin {
    uses = { store = true },
    services = {
        tasks = {
            records = { prefix = "task/" },
            queries = { list = heiko.records.list },
            commands = {
                finish = function(_task)
                    return { done = true }
                end,
            },
        },
    },
}
```

On the computer, the adapter loads the current record inside a transaction,
checks identity, authority and revision, and passes an immutable record to
`finish`. The return value is a patch. Reject unknown fields, attempts
to set identity or revision and invalid values before committing. The
adapter owns the revision, write and operation result. A retryable
transaction can run a pure handler more than once. Enforce the call's
limited capabilities at dispatch, including calls through helpers. A
reader cannot write and a records handler cannot perform external work.

`heiko.records.list` reads at most the limit plus one and reports overflow
for a complete list beyond that limit. For a growing collection, register
`heiko.records.page` as the handler for a paged query.

```luau
list = {
    limit = 25,
    returns = { paged = { sort_by = "title", filter_by = "open" } },
}
```

Declare the sort and filter fields in the public row schema. When a query
declares a filter, pass its value as the only argument, such as
`heiko.services.tasks.list(true)`. Rows are ordered by the declared field
and then by record ID. The native read protocol carries the continuation for
the exact query and store revision. A changed store revision requires a new
read from the first page.

Existing stores can implement a lookup, a bounded reader and a
transactional handler directly. Keep the same client interface and the
same checks around that handler. For example, Issues can keep its
[graph and update rules](../../plugins/heiko-issues/src/issues.luau).
An external action such as saving a file needs a separate effect handler
with explicit confirmation, outcome tracking and reconciliation.

## When a page needs state

Use the [component contract](luau-ui.md#one-versioned-client-contract)
when the next read depends on a filter, a form spans several steps or an
outcome should change the route. The same `tasks.list()` descriptor can
be returned from `select`. `view` receives the resulting snapshot.
`update` can use [`heiko.machine`](../../crates/plugins/heiko-luau-plugins/src/heiko.luau)
to handle local events, submit a typed binding and react to an outcome.
A control either binds directly to an operation or sends a local event.
Only one handler can submit it.

Declare a stateful row editor in the existing project page's `editors`
list. The [`project-row-editor` example](../../crates/heiko-plugin/examples/client-sdk/project-row-editor.luau)
imports the unchanged [`stateful-edit` helper](../../crates/heiko-plugin/examples/client-sdk/stateful-edit.luau).
The page owner, editor ID and provider record ID identify the instance.
`input_fields` maps the helper's named inputs to public fields in the
page query. `edit.key` names the edit base that `update` receives and
`edit.source` uses the same typed query as the list body.

Opening **Edit** captures the row's inputs and revision. The helper's
**Review** step changes its own model, and **Finish** submits the captured
revision through the same command queue as a direct list action. A newer
read can reorder rows while the editor stays attached to its original
record. Closing the editor or leaving the page releases its local model.
An admitted command remains recoverable through the host after that point.

Add a `label` to name an editor's button and its retry action. A page with a
single unnamed editor uses **Edit**. Give each editor on a page with multiple
editors a distinct label, such as **Edit task** and **Archive task**. Labels
may contain up to 80 characters. The editor `id` continues to identify its
mounted state when the label changes.

Generate a row-editor starter with the matching schema pin, test and preview
records. Both preview records include the public `note` field.

```sh
heiko-plugin new checklist --ui --row-editor
mkdir -p fixture-tasks/src
heiko-plugin examples provider-manifest > fixture-tasks/heiko.toml
heiko-plugin examples row-editor-contract > fixture-tasks/src/contract.luau
heiko-plugin examples row-editor-provider > fixture-tasks/src/plugin.luau
cd checklist
heiko-plugin pin-client . --provider ../fixture-tasks --update
heiko-plugin check .
heiko-plugin types .
heiko-plugin test . --jobs 1
heiko-plugin preview . --headless
heiko-plugin install ../fixture-tasks
heiko-plugin install .
```

These installs commit the tested packages to the computer's plugins
repository. The schema pin and fixture make offline validation possible.
Open **Plugins** in Heiko, enable and approve the matching `fixture-tasks`
provider, then approve the checklist layout's requested access. Heiko
resolves the live service when its registry loads the packages. Open
**Checklist** in the project's contributed pages once the layout is active.
If the page is missing, check the layout's status in Plugins. Generating
the provider files or refreshing the pin alone leaves the service inactive.

To restore the example preview records, run
`heiko-plugin examples row-editor-preview > preview/default.json` from the
row-editor package. The ordinary `heiko-plugin new checklist --ui` starter
uses the direct-button checklist contract and its own fixture.

The [row-editor screen test](../../crates/heiko-plugin/examples/client-sdk/row-editor-test.luau)
uses `page:open_editor(editor_id, record_id)` to open the visible editor.
`page:press_editor(editor_id, record_id, control_key)` presses a named control
inside it. A local transition returns `nil`. A submit returns the captured
request for `page:deliver`, which can hold the answer or the refresh.

Keep four distinct kinds of state visible in the API.

| Author needs                         | Handle or value                                 | Lifetime                                                       |
| ------------------------------------ | ----------------------------------------------- | -------------------------------------------------------------- |
| Expanded section, filter, modal step | Local model                                     | Mounted instance, optionally restored on compatible reload     |
| Focus, preedit, scroll anchor        | Keyed native control                            | Window and stable control identity                             |
| Shared title and body                | Workflow edit session with typed field bindings | Survives different layouts and reconnects                      |
| Pending Save                         | Operation handle and status                     | Independent of the component, VM and transport acknowledgement |

For [an issue editor](luau-ui-sync.md#what-a-package-author-writes),
capture the base when opening the form. Validate locally for feedback.
The provider checks again. Keep the submitted draft versions until success,
preserve later edits and expose a conflict with both values. A different
layout can resume the same edit. Local navigation on success belongs only
to the instance that submitted it. A workflow that must run while the
device is closed belongs in the host actor.

## Test the interaction

The starter writes this fixture to `tests/checklist.luau`. The test mounts
the checklist and clicks the real Rune control for an exact record.

```luau
--!strict
local t = require("heiko").test
local tasks = t.service("tasks")

t.screen("finish one checklist record", function(app)
    local page = t.mount(app, {
        project = "sample",
        records = { [tasks] = {
            { id = "mail", title = "Mail", done = false, revision = "r1" },
            { id = "invoice", title = "Invoice", done = false, revision = "r2" },
        } },
        commands = { [tasks] = { finish = { done = true } } },
    })
    local request = page:press(tasks.finish, "invoice")
    t.equal(request.record, "invoice")
    t.equal(request.expected, "r2")
    t.equal(page:deliver(request).status, "ok")
    t.equal(page:stats().operations, 1)
    t.equal(page:stats().writes, 1)
    t.equal(assert(page:record(tasks, "mail")).done, false)
    t.equal(assert(page:record(tasks, "invoice")).done, true)
    app:assert_text("Completed Invoice")
end)
```

`page:press` finds exactly one live binding for the operation and entity,
checks that the control is hittable, clicks it in Rune and returns the
captured request. Missing, ambiguous, disabled or obscured controls should
explain why the press failed. Allow disambiguating by component instance.
Never invoke the handler as a shortcut. `page:deliver` drives the service
and redraws. `page:record` inspects the isolated store independently of
the visible text. A layout-only test can supply a typed fake service with
scripted reads and outcomes instead of seeding a real provider.

Use [`t.screen_property` and the UI journeys](../../tests/ui/README.md)
for sequences. Give authors a test clock and explicit controls for
refresh, disconnect, delivery, rejection, reply loss, restart and reload.
Let them permute events without sleeps. Check targets and effect counts
with an independent model. Record the seed, minimized trace, revisions
and last rendered keys on failure. Assert the intended tests ran, including
the case count for properties.

### How a click keeps its meaning

1. The renderer keys a control by owner, logical surface, entity and
   local control key. Derive unambiguous keys for simple rows and require
   explicit keys for repeated controls. Labels and indices cannot identify
   an action. Compatible reloads can reuse this key to restore focus.
2. Bind the operation to a genuine query row or edit session. A table
   with the same fields has no provenance. Reject a copied row, a row
   from a different scope and a forged revision. Register the binding
   against the live instance and its data version.
   Pass an opaque handle to Rune. Expire it if the binding changes, the
   package reloads or the instance unmounts. A repaint alone preserves it.
   Allocate a fresh instance ID outside the reloadable VM on each mount,
   including a compatible reload. Only the current native mount can resolve
   an activation. Reject stale input before looking up a target.
3. On activation, validate the handle and capture a request. The adapter
   supplies the provider, method version, scope, record ID, expected
   revision and operation ID. Once captured it survives a row reorder.
   Delivery still rechecks the current grant and record. Route the
   eventual result by operation ID.

## Style a piece

Use `ui.style(piece, options)` to customize a piece with the current Rune
theme. Text accepts `text = "caption"`, `"body"` or `"heading"`. Text,
badges and buttons accept semantic `tone` values `neutral`, `good`, `warn`,
`bad` and `info`. Rows and stacks accept `spacing` values `none`, `small`,
`normal` and `large`, and cross-axis `align` values `start`, `center` and
`end`.

Buttons accept `accessible_name`, `selected` and `disabled`. Use an
accessible name when the visible label needs more context. Rune announces
the selected state and omits disabled buttons from keyboard traversal and
action dispatch. The native renderer supplies hit targets, text wrapping and
theme values. Mounted native surfaces own their presentation.

## Open an anchored overlay

A window root can return `ui.window(body, overlays)`. Give each
`ui.overlay` an ID, an accessible label, a kind of `"popover"` or
`"sheet"`, a content piece and the stable key of its opener. The
opener uses `nav.open_overlay(id)`. An optional close button uses
`nav.dismiss_overlay(id)`.

```luau
local trigger = ui.button("Options", nav.open_overlay("options"), "options-trigger")
return ui.window(ui.stack({trigger, body}), {
    ui.overlay {
        id = "options",
        anchor = "options-trigger",
        kind = "popover",
        label = "Options",
        content = ui.button("Close", nav.dismiss_overlay("options"), "close-options"),
    },
})
```

Rune positions the overlay inside the window's usable space and limits
the active stack to two levels. A nested overlay's opener belongs to the
current overlay. Escape, Android Back and outside clicks dismiss the top
layer through Rune. Removing an opener closes its layer and any layer
above it. Native permission and recovery screens take priority.

## Bind a keyboard shortcut

A root can declare `shortcuts = { { chord = "mod+shift+j", control =
"open-history" } }`. Use the same control key when calling
`ui.button("History", nav.go({route = "history"}), "open-history")`.
`mod` means Command on macOS and Control elsewhere. The native control
advertises its platform label to assistive technology.

The shortcut follows the current frame's live control. Hidden controls
have no live shortcut. Duplicate chords and native editing, Back and
dismissal keys are refused. Focused text fields and trusted overlays
handle their own input first.

## Link to a mounted project page

A mounted `ui.project_page` has one qualified address and title. The
sidebar, search palette and `window.project_pages` use that same entry.
A root can pass `entry.address` to `nav.go({route = "plugin", address =
entry.address})`. The address carries the active project and any string
route parameters. Navigation rechecks scope and availability when the
person activates a link.

A desktop window can register pages from its selected, approved cached layout.
If an installed package already owns the same page address, the installed page
keeps its mount and authority. Removing it lets the selected cached layout
supply the address under its publisher's grant. Switching layouts retires the
cached release's own mounts.

## Read the selected run header

A root receives `window.run_header` when the current route names a run in
the active project. The version-one read provides its project, ID, title,
status and opaque revision. A disconnected replica marks a cached header
as `stale`. The `unavailable` state has no header. A title or status change
invalidates the previous revision. A transcript or an unrelated run can
change without invalidating this read.

## Filter workspace repositories

When the current project shows a combined diff, a root can read
`window.workspace_repositories` for the repository names and the current
selection. Create a button with `nav.workspace_repository(name)`, or call
it without a name to show all repositories. Each binding carries the
displayed project, snapshot revision and filter. Rune checks these again
on activation, then applies the same local reducer as the built-in control.
The filter works from a cached workspace while disconnected and sends no
host command. Shared text fields and service commands use their own
native bindings.

## Open the desktop workspace terminal

`window.workspace_terminal` lists the available repository names and tells
the root whether the native picker is open. Use `nav.workspace_terminal`
with `{ kind = "open" }` to open the picker in a multi-repository workspace
or launch directly in a single-repository workspace. Use
`{ kind = "cancel" }` to close the picker. While it is open, a
`{ kind = "launch", repository = name }` action selects a listed repository.
Omit `repository` to select the workspace root. The host resolves the
directory and chooses how to open its terminal.

## The edit loop

Map `require("heiko")` to a generated module per role. A client sees UI,
allowed services and presentation helpers. A provider sees its hooks,
granted libraries and typed handler signatures. Tests also see the harness.
A helper shared by two roles sees only their common pure subset. The editor
command and strict check use the same role map. Generated files stay outside
`src/`. Completion and hover use the projected types, and definitions of
locally provided services link to the authored contract.

### Edit a Heiko package in Neovim

From the Heiko checkout, build the command and start Neovim from the
development shell. The shell supplies `luau-lsp`.

```sh
nix develop
cargo build --locked -p heiko-plugin --target-dir "$PWD/target"
export PATH="$PWD/target/debug:$PATH"
heiko-plugin new garden --ui --in /tmp
nvim /tmp/garden/src/client.luau
```

With a package source open, start the language server for that package.
[Neovim documents this configuration in its LSP reference.](<https://neovim.io/doc/user/lsp/#vim.lsp.start()>)

```lua
local root = assert(vim.fs.root(0, "heiko.toml"))
vim.lsp.start({
  name = "heiko-luau",
  cmd = { "heiko-plugin", "editor", root },
  root_dir = root,
})
```

Use completion on `tasks.` and hover on `task.title`. The starter annotates
the row with `index<heiko.ServiceRows, "tasks">`, using the selected pin's
row type. Go to definition on a local service method to open the authored
contract. The adapter stages
the SDK and current buffer in a temporary directory. Diagnostics and
locations refer to the original files. Changes to the manifest, contract
or service lock take effect when the server restarts.

Run the offline editor smoke test from the Heiko checkout.

```sh
nix develop -c cargo nextest run --locked --cargo-profile release-tests \
  -p heiko-plugin -E 'test(client_editor_imports)'
```

Report the original file, span, role, error code, expected type and a
repair in text and JSON. Include both ends of a contract mismatch.
For example, the checker should tell an author that
`src/client.luau:13` uses `tasks.finsh` and point to `tasks.finish` in
`src/contract.luau`. For denied access show the import chain and required
grant. A preview inspector should explain the selected provider, active
contribution, row key, revision, pending operation and last rejection.
Redact secret values and private payloads.

Run preview against disposable fixtures with no installation, live
credentials, real writes or sync publication. Recheck affected imports
on save and stage a fresh VM. Keep the last valid frame and show a
diagnostic if validation fails. Preserve compatible keyed fields and
scroll position on success. A changed model schema resets local state
unless the author supplies a pure migration. A reload cannot migrate
shared data, repeat an operation or acquire additional grants.

A stateful component can declare a positive integer `schema_version` and
`migrate(model, previous_version)`. The hook receives the old immutable
presentation model and returns the new model. An earlier unversioned
model supplies `nil` for `previous_version`. Each keyed instance migrates
when its schema changes. A component without a migration starts from
`init` on a schema change. The client validates the new model and first
frame before replacing the active instance.

## Historical implementation proposal

This proposal and the experiments below describe the December 12, 2026
research checkout at `490b181069f2`. Use the commands above for the current SDK.

### Loader changes and migration

1. Extend [`WrittenManifest`](../../crates/heiko-ui-plugin/src/luau.rs)
   with the optional contract path and client section. Default the
   opted-in entry to `src/client.luau`. Keep host-only packages working
   unchanged, including a custom `entry`. Never interpret an existing
   helper named `client.luau` as an entry by accident. Update
   [discovery](../../crates/plugins/heiko-luau-plugins-host/src/packages.rs)
   and [loading](../../crates/plugins/heiko-luau-plugins-host/src/runtime.rs)
   together so a client-only package needs no dummy `plugin.luau`.
2. Build a dependency graph per entry from literal imports. Reject cycles,
   dynamic imports, private or forbidden dependencies and unknown hook
   names in the new API. Validate shared helpers in both environments.
   Enforce the allowed module set in the VM too. The client bundle contains
   its reachable sources, allowed assets and public contract data. A test
   change can rerun tests without changing the installed UI digest.
3. Generate both sides from the contract. Check sample packages and
   deliberately broken variants alongside [the existing parity tests](../../crates/plugins/heiko-luau-plugins-host/tests/parity_table.rs).
   Make the [authoring instructions](../../crates/plugins/heiko-luau-plugins-host/skill/SKILL.md),
   CLI starter, editor examples and test fixtures use the same examples.
   Treat every documented sample as a test. Preserve the existing
   [approval and override rules](../decisions/0066-built-in-luau-plugins-can-be-forked-and-disabled.md).
4. Migrate one contribution at a time. Keep existing actions and remote
   trees behind the [legacy adapter](../../crates/plugins/heiko-luau-plugins/src/ui/embed.rs).
   For [Outputs](../../plugins/heiko-outputs/src/plugin.luau), move
   **Open run** to a local typed route. Keep **Save** on the computer
   with its file grant and explicit destination. A download to the phone
   would be a separate device operation. Exercise both actions with a
   disconnected phone and a revoked grant. Never register the same action
   through both paths.
5. Prove that an external package can add a status line, reuse a service,
   wrap a composer and replace the root using only the documented SDK.
   Run the same interaction tests across layouts. Follow the
   [sync rollout](luau-ui-sync.md#order-of-work) for real writes and
   recovery. Keep the existing UI as the default until these gates pass.

### What the experiments proved

**Current CLI.** I generated `dx-notes` with `heiko-plugin new` and
changed only the starter button's action from `reset` to `resett`.
`check` and both tests passed, including 16 generated cases. An extra
screen test rendered the inspector, clicked **Start again** and dispatched
the captured action. It passed on the original at 390 and 1440 px. The
mutation failed with “the plugin has no action resett”. An unknown
`pagesx` hook also passed `check`. A test filter matching nothing did
fail as expected.

**Current loader.** The [26 bundled plugins](../../plugins/built-in.toml)
include 18 with at least one of `view`, `project_data`, `page`, `pages`,
`app`, `settings_view` or `setup`. Eleven declare 60 actions in total.
All 78 plugin source files were reachable from their respective entries
using the [literal import scanner](../../crates/heiko-luau/src/lex.rs).
This establishes reachability only. The loader rejected `[client]` and
`src/ui/root.luau`. An unused sibling containing a top-level error broke
`check`. Loading every sibling would run test and host modules too.

**Types.** With generated modules, standalone Luau 0.738 and 0.748 in
strict mode accepted the status line, composer wrapper, both layouts and
the records provider. Sixteen negative variants failed, including a misspelled
method, access to a private draft, a missing handler, a string passed
as a row, a write to an immutable row and client store access. A generic
`ui.each(rows, callback)` prototype needed an explicit row annotation.
`tasks.list():each(callback)` inferred it. A patch with both `done` and
an extra `don` passed static checking. Runtime validation rejected the
entire patch and left the record and revision unchanged.

**Interactions.** An adapter translated the examples to the existing
`heiko-plugin test` harness. Eight tests passed. The same seven lower-level
tests also passed with a custom provider. Each run exercised both layouts
at seven fixed widths and 80 generated cases varying width, layout, target
and order. The author test passed unchanged with the second layout, two
identical button labels and a different storage prefix. Deliberately
changing the target, skipping the write, bypassing the revision check or
accepting an expired click made the corresponding test fail.

**Control identity.** A ninth test saved the second button's Rune ID,
reversed the rows, refreshed task B and clicked that ID again. With
[positional keys](../../crates/heiko-ui-tree-rune/src/render.rs) it
selected A. This demonstrates what happens when a headless test reuses
an element ID. A fresh tap on the live app was outside the experiment.
In a disposable build, keying the button by mount and control made all
nine tests pass. The button still selected B, now at `r8`. An expired
click was rejected. The previously submitted request retained `r7`.
Test a revision change **without moving the row** too. A reorder alone
can hide a missing generation check because the slot also changed.

**Reload.** Two copies of the prototype adapter simulated a VM restart.
Each local counter issued the same first instance ID. A click for
`garden/a` activated `garage/b`. A shared allocator rejected the old
click while the new one still worked. Give these IDs a native owner
whose lifetime spans package changes.

**Other contributions.** The status example produced the expected
line only for a linked run. Wrapping a stand-in Send button kept its
original action and arguments at both widths. A duplicate mount failed.
In a copy of Outputs I clicked **Open run**
and **Save to Downloads** at 390 and 1440 px. The first emitted one
navigation request. The second wrote the expected bytes in the fake
filesystem and the page showed the saved path.

**Limits.** The probe rewrote imports to local shims and ran the two
roles in one test VM. It used actual Rune hit testing and clicks, a fake
project store and manually controlled delivery. The stock test adapter
matched simple buttons by traversal order and checked the emitted action.
The second used test-only numeric keys. Production must mint its own
keys outside Luau. Editor integration, role isolation, installation, hot
reload, persistent queues, a real phone and end-to-end authorization
remain untested here.

## Publish an approved layout to paired devices

Open **Client releases** on the desktop Plugins page. **Last preview** tracks
the source revision that rendered in the authoring window. **Active** shows
the approved archive available for publication, and **Published** shows the
generation and archive digest paired devices can request. Choose **Review
publication** and confirm the displayed digest. Heiko checks the same build
and provider approvals again when it commits the publication.

On a paired phone, **Follow within these permissions** selects releases from
the host under the reviewed grants. **Pin this release** keeps the current
verified layout. **Use previous release** selects the previous approved
archive available on that phone. **Use built-in interface** changes the local
choice. Publishing an approved older build assigns a new generation so
followers can take the rollback.

## Pack a standalone client layout

Run `heiko-plugin pack-client . --out current.bundle` to produce the archive
and its adjacent `current.sha256` file. The command validates the captured
layout before staging either output.

Pack commands in the same output directory share a lock. Both new files are
staged before either destination is replaced. If replacing the digest fails,
the command restores the previous archive or removes the new archive at a
fresh destination. The reader verifies the digest each time it opens the
pair. A reader can reject a mismatched pair during replacement or after a
process stops between the two renames. Repacking produces a complete pair.
If the filesystem also prevents rollback, the command reports where it
saved the recovery files.
