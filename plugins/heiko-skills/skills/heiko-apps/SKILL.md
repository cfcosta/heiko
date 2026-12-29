---
name: heiko-apps
description: Build an interactive app for a named Heiko agent, add a view or action, edit its records, or restore an earlier version. Use when someone wants a tool they can keep using inside the agent’s workspace.
---

# Build an app for your workspace

Start with the task the person wants to do again. Use their words for the page, fields, and actions. For a single reminder, use a schedule. For work that belongs to a teammate, send a local issue. An app is useful when the person needs to revisit records and interact with them.

## Look before publishing

Call `tools.app_list({})` in Codemode. If an app already covers the task, call `tools.app_read({app = id})`. Keep the existing data and write a test for the requested change. The returned `files` map contains the whole program and tests.

For a new app, call `tools.app_guide({})`. It gives the current interface, limits, and a tested example. Adapt its files in memory before publishing. This is how to install the example when the person actually wants a notebook.

```luau
local starter = tools.app_guide({}).example
local installed = tools.app_publish(starter)
return { title = installed.view.title, pages = #installed.view.pages }
```

An app needs no repository. Its short lowercase id stays fixed. The title in its view becomes a link in the agent’s workspace.

## Resume an edit

`workspace_list({})` includes unpublished apps. Read `local draft = tools.workspace_read({app = id})` to pick up another session’s work or an edit made directly on disk. Its `change.files` contains the editable source. `app_read` always returns the published version and current records.

```luau
local draft = tools.workspace_read({ app = "customers" })
-- Edit draft.change.files and call workspace_save(draft) to pause here.
local checked = tools.app_test(draft.change)
return { pages = #checked.view.pages, tests = checked.tests }
```

Publish `draft.change` when the intended work is ready. Re-read if either the draft or live copy changed. Preserve edits the person made.

## Write the program

Paths in `files` are relative to `apps/<id>/`. Keep `app.luau` small. Use it to assemble the pages and route actions. Give each page its own sibling module and add a test in `tests/` for each new workflow. In `apps/customers/`, the entry loads `customers.luau`, `pipeline.luau` and `follow-ups.luau` with `require("customers")`, `require("pipeline")` and `require("follow-ups")`.

The host starts fresh Luau for every call. Keep records in the returned data. All pages see the same records.

- `init(ctx)` returns the initial data once. Use `array({})` for an empty list. Start with the person’s records or an empty workspace.
- `view(data, ctx)` returns a title and pages. Each page has a title and a body built with `require("heiko").ui`. Put `daily = true` on the view when the result depends on `ctx.today`, the local date in YYYY-MM-DD format.
- `update(data, action, args, fields, ctx)` handles one button. Return the new data. Give records stable ids. Parse edits into a complete record before replacing the old one. Use `error("Enter a valid date", 0)` for a problem the person can fix.

Use `ui.input(id, { initial = value })` for an editable record. Untouched fields retain that value. Edit buffers stay in the window until a successful action. Use `keep = true` only for a draft that should survive a successful action.

Keep secrets and private fields out of views and button arguments. An app has no ambient access to tools, accounts, files, or network services. Perform outside work as the agent using granted tools.

## Offer an export

Use `ui.csv("Export CSV", "contacts")` for a download. Implement `export(data, action, args, ctx)` to return `{columns = {"Name", "Amount"}, rows = {{"Lea", 180}}}`. Use up to 64 columns, 10,000 rows and 512 KiB. Each row needs one text, numeric or boolean value per column. Use an empty string for an absent value.

Export every matching page. Label the action when a filter is active. Keep the export read-only and include only the fields the person expects. The person chooses where to save the file. A download is separate from a button and has no `app_press` ordinal.

## Test and release

Place tests in `tests/<name>.luau`. Require the app with `require("app")` and use `require("heiko").test`. Exercise a real change and an invalid edit. Include an existing record when testing a replacement.

Use `tools.app_test({ app = id, files = files, base = version })` to run tests and preview the view. It leaves the workspace unchanged. Omit the base for a new app.

Publish the complete file set. For an edit, pass `base = current.app.target.version`. A failure leaves the current program and records in place. If someone edited a record in the meantime, read the latest version and reapply your change.

`tools.app_press` takes the current target and one-based page and button numbers. Count buttons in reading order, including table cells. Use the returned target for the next press. A press changes real records. Use the package tests for experiments.

Restore the previous program with `tools.app_revert(current.app.target)`. It must still render the current records. Tell the person what changed and where to use it.

## Work with a teammate

Use a handoff when another named agent should own a change. Read the source and tests first. Make sure they contain no private records or credentials. Include only the necessary brief. The optional `app` field shares that exact revision’s modules and tests with the assignee when their issue is filed. It gives them no access to app records.

```luau
local current = tools.app_read({app = "notes"})
return tools.agent_handoff({
    to = "atlas", key = "export-notes",
    brief = {title = "Export notes as CSV", criteria = {"One row per note"}},
    app = current.app.target,
})
```

As the assignee, read the local issue. Pass the event’s `request` to `tools.app_checkout({request = request})`. Edit the returned `files` in memory. Include a test using invented data. Submit one proposal using `tools.app_propose({request = request, files = files, summary = "Export one note per row"})`. It runs against fresh data. The owner gets a proposal event. An identical retry is safe.

As the owner, inspect `tools.app_review({key = "export-notes"})`. Check the code, criteria and tests. When `outdated` is true, the program changed after the handoff. Reconcile the files with the latest version. Otherwise preview `review.change` with `tools.app_test`. This uses a copy of the latest records, including edits made during the handoff. Publish the reviewed change with `tools.app_publish(review.change)` when ready.

## Worked example

The customers example includes a customer list, sales pipeline, and daily follow-ups. Load it from the skill in Codemode. Read the modules and tests, then adapt them to the workflow the person requested.

```luau
local example = tools.skill_example({ name = "heiko-apps", example = "customers" })
local installed = tools.app_publish({ app = "customers", files = example.files })
return { title = installed.view.title, pages = #installed.view.pages }
```

This starts an empty tracker. Use `app_read` to edit an existing one. The example stays unchanged when you edit your copy.
