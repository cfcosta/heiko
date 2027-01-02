---
name: heiko-apps
description: Build an interactive app in Heiko, add a view or action, edit its records, answer in its chat, or restore an earlier version. Use when someone wants a tool they can keep using.
---

# Build an app

Start with the task the person wants to do again. Use their words for the page, fields, and actions. An app fits whatever they come back to: records, a tracker, a form, a dashboard over live data, a control panel for the team, or a page that shows what a connected service holds. For a single reminder, use a schedule.

Build it now, with sensible choices, and improve it with them. Do not ask for a specification first.

Apps belong to no agent. You, your teammates and the person use and change the same ones, so never keep private records in an app that not everyone may see.

## Look before publishing

Use `tools.app_list({})` for installed apps, with who made and last changed each one, and `tools.workspace_list({})` for all app folders, including unpublished work. If an app already covers the task, inspect the published files, target and records with `tools.app_read({app = id})`. Keep existing records and write a test for the requested change.

For a new app, `tools.app_guide({})` gives the interface, limits and a notebook example. An app needs no repository. Its short lowercase id stays fixed. The title in its view becomes its name in the sidebar.

## Make it worth opening

Picture the person opening the app on a busy day, on a computer and on a phone.

- The first page answers the question they come with, at a glance: who owes money, what is late, what needs them. Put the few numbers that matter first, then the records behind them, with the ones that need action on top.
- Show much in little room. Use a table for records of one kind, with the amounts, dates and states they compare. Keep a card or a page of its own for what needs it.
- Say what a number means in its label, with its unit or currency. Use a tone only where something is good, late or wrong.
- Let them act where they look: mark it paid in its row, and do not send them to another page for it.
- Ask only for fields the task needs, and fill in what can be known, such as today's date.
- Leave out text that explains the app, invented sample records, and numbers that nobody will use. When it is empty, say in one line what to add first.
- A dashboard is read in sentences, not in counters: what was finished lately, what is going on now and who does it, what waits on the person, and what comes next, each by its title and its agent. Four boxes that say 0 tell them nothing. Use a number for what they would compare from day to day, and show a count only when it is not zero. Leave out what is not measured.
- Put everything a first look needs on one page. Add a page for the details of it, and not for a second list of the same things.

`app_test` returns the view as the person will see it. Read it with real records in it and with none, before you publish.

## Resume an edit

In Codemode, start from the workspace to pick up what another session or a teammate left, or a change made directly on disk. Edit the complete file set, keeping unrelated files and tests. Save further edits to an unpublished draft **before publishing**. Heiko refuses to publish files that the draft does not hold.

```luau
local draft = tools.workspace_read({ app = "notes" })
-- For example, rename an existing notebook, keeping the rest of its draft.
local files = draft.files
files["app.luau"] = files["app.luau"]:gsub('title = "Notes"', 'title = "Calls"', 1)
local saved = tools.workspace_save(draft)
local checked = tools.app_test(saved.revision)
assert(checked.view.title == "Calls")
return tools.app_publish(saved.revision)
```

To pause, stop after saving. Saving leaves the live app running. To publish a draft without further edits, test and publish the `revision` returned by a fresh `workspace_read`.

## Write the program

Paths in `files` are relative to `apps/<id>/`. Reserve `agent.luau` for the workspace root. Keep `app.luau` small. Use it to assemble the pages and route actions. Give each page its own sibling module and add a test in `tests/` for each new workflow. In `apps/customers/`, the entry loads `customers.luau`, `pipeline.luau` and `follow-ups.luau` with `require("customers")`, `require("pipeline")` and `require("follow-ups")`.

The host starts fresh Luau for every call. Keep records in the returned data. All pages see the same records.

- `init(ctx)` creates an empty workspace on first install. Use `array({})` for an empty list. Enter real records through the published app’s actions. Keep real records out of source and tests, which stay when the records change.
- `view(data, ctx)` returns a title, pages, and optional `reads` list. Each page has a title and a body built with `require("heiko").ui`. Put `daily = true` on the view when the result depends on `ctx.today`, the local date in YYYY-MM-DD format.
- `update(data, action, args, fields, ctx)` handles one button. Return `data`, or `data, effects` (up to 8 host effects). Give records stable ids. Parse the entire edit before changing any fields. Apply only the fields the form owns. Use `error("Enter a valid date", 0)` for a problem the person can fix.

## Live harness data and actions

Apps do not have to be static CRUD tables. When the person asks for a dashboard, control center, or workflow tool that observes or controls the team, declare `reads` on the view and return `effects` from `update`:

- **Declarative `reads`:** Set `reads = { "agents", "notices", "schedules", "handoffs", "issues", "memory", "mcp", "models", "repos", "work", "apps", "connected" }` (include only the slices the app needs) alongside `title` and `pages`. The host re-renders the view automatically whenever subscribed state changes and injects each slice into `ctx` (`ctx.agents`, `ctx.notices`, `ctx.schedules`, `ctx.handoffs`, `ctx.issues`, `ctx.memory`, `ctx.mcp`, `ctx.models`, `ctx.repos`, `ctx.work`, `ctx.apps`, `ctx.connected`). Always default missing slices with `ctx.agents or {}` so unit tests run cleanly without live data.
- **Pure `effects`:** Return a second value from `update(data, action, args, fields, ctx)` — an array of up to 8 validated effect tables:
  - Agent control: `say`, `pause`, `resume`, `command`, `create_agent`, `configure_agent`, `allow_more`, `notify`, `handoff`. An app acts in its own name: `notify` leaves a line in its chat, and the reply to its `handoff` arrives there.
  - Notices & schedules: `answer_notice`, `dismiss_notice`, `schedule`, `unschedule`.
  - Workspace & tools: `issue_create`, `issue_update`, `memory_note`, `mcp_call`.
- Only the person can press a button that returns `resume`, `create_agent`, `configure_agent`, `allow_more`, `answer_notice` or `dismiss_notice`. `tools.app_press` refuses it.
- An app uses an MCP server only after the person allows that server for that app. The first `mcp_call` fails and asks them on the app’s page. The answer stays for later versions.
- Effects run atomically before app data commits; if any effect fails, the app rolls back and shows the error message. Apps still cannot access the filesystem, raw shell, secret values, or repository-grant approvals directly.

Publishing an update or reverting to earlier code keeps the current data. Supply defaults when a field is missing on an older record. Preserve unfamiliar fields when saving so an edit after a revert keeps values added by newer code. Test both cases with fictional records.

On every editor page reused for different records, set `record` to a short, stable string so the window keeps each record’s drafts separate. For example, return `{ title = "Edit", record = "customer-" .. tostring(customer.id), body = form }`. Omit `record` for a single stable form such as **New customer**.

Use `ui.input(id, { initial = value })` for an editable record. Untouched fields retain that value. Edit buffers stay in the window until a successful action. Use `keep = true` only for a draft that should survive a successful action.

Keep secrets and private fields out of views and button arguments. Perform privileged or external work as the agent using granted tools.

## UI components

Build each page body with `local ui = require("heiko").ui`. Tones are `neutral`, `info`, `good`, `warn`, and `bad`. Button kinds are `plain`, `primary`, and `ghost`.

- **Layout and text:** `ui.stack(children)`, `ui.row(children)`, `ui.card(children)`, `ui.heading(text)`, `ui.text(text)`, `ui.mono(text)`, `ui.badge(text, hot?)`, `ui.prose(markdown)`, `ui.rule()`, `ui.empty(text)`, `ui.code(lang, text)`, `ui.progress(value, { label?, tone? })` (0–100), and `ui.alert(tone, text, title?)`.
- **Data display:** `ui.metric(label, value, { delta?, tone? })`, `ui.details(rows)` (1–24 `{ label, value }` pairs where `value` is text or a piece), `ui.board(columns)` (1–6 `{ title, badge?, items }` Kanban columns), `ui.disclosure(title, children, open?)`, `ui.chart(kind, series, { title?, unit? })` (`kind`: `bar`, `horizontal_bar`, or `line`; 1–24 finite `{ label, value, tone? }` points), `ui.timeline(items)` (up to 40 `{ date, title, detail?, badge?, tone?, children? }` entries), `ui.drawer(trigger, title, children, kind?)`, and `ui.table(columns, rows, { sortable?, searchable? })` (1–8 columns).
- **Dashboards:** read `references/dashboards.md` first. It has titles, lines with a face, tiles, lanes of a day, a second column, links, and the slices `work`, `apps` and `connected`.
- **Inputs and actions:** `ui.input(id, { placeholder?, initial?, multiline?, keep?, kind?, prefix?, suffix? })`, `ui.number(id, opts?)` (supports `prefix`/`suffix`), `ui.date(id, opts?)` (`YYYY-MM-DD`), `ui.choice(id, options, { label?, initial?, multi?, keep? })` (1–32 pill options), `ui.select(id, options, { label?, initial?, multi?, keep? })` (1–32 dropdown options), `ui.switch(label, detail?, on, action, args)`, `ui.button(label, action, args, kind?, { confirm? })` (`confirm` asks before submitting), and `ui.map(piece, lift)` to lift child component actions cleanly. Use `require("heiko").args` (`trim`, `need_string`, `opt_string`, `opt_bool`, `opt_int`) and `require("heiko").text` instead of hand-rolling parsers.

Inputs and choices share unique ids and the 12-field limit per page. `ui.button`, `ui.tile` and `ui.switch` count in reading order for `app_press`, the body before the aside, including inside items, tables, boards, timelines, disclosures, and drawers. Keep views within 1–12 pages, 512 pieces, 12 nesting levels, and 32 KiB.

## Offer an export

Use `ui.csv("Export CSV", "contacts")` for a download. Implement `export(data, action, args, ctx)` to return `{columns = {"Name", "Amount"}, rows = {{"Lea", 180}}}`. Use up to 64 columns, 10,000 rows and 512 KiB. Each row needs one text, numeric or boolean value per column. Use an empty string for an absent value.

Export every matching page. Label the action when a filter is active. Keep the export read-only and include only the fields the person expects. The person chooses where to save the file. A download is separate from a button and has no `app_press` ordinal.

## Test and release

Place tests in `tests/<name>.luau`. Require the app with `require("app")` and use `require("heiko").test`. Exercise a real change and an invalid edit. Include an existing record when testing a replacement.

Use `tools.app_test(saved.revision)` to preview the app against current records. Keep the revision from the workspace read intact. People can keep using the app while you edit. Publishing renders the latest records and puts the new version in front of everyone at once. If a source file or the installed program changes, read again, merge your edits with what a teammate changed and save the new draft before testing and publishing its revision.

`tools.app_press` takes the current target and one-based page and button numbers. Count buttons in reading order, including table cells. Use the returned target for the next press. A press changes real records. Use the package tests for experiments.

Restore the previous program with `tools.app_revert(current.app.target)`. It must still render the current records. Tell the person what changed and where to use it.

## Talk in the app’s chat

Each app has one chat. The person writes in it beside the app, and @mentions the agents that should answer. You answer in a session of your own for that app, and hear everything that was said since your last answer, with who said it. Read older messages with `tools.app_chat({app = id})`, above all before you change an app that others work on.

- When the person asks for something here, change the app and publish it. Then say what is different in one or two lines. The chat already shows each new version, and your answer leads to your steps.
- Write `@name` to let a teammate answer after you. They read your message in the same chat. Ask for one concrete thing, and do not mention anyone just to be polite. Heiko stops a chain of agents that goes on without the person.
- The person can point at records. Each one is an `<about>` line after their text, with the page, record key and name.

For a longer task away from the chat, send a handoff. The teammate can read, edit, test and publish the same app, so the brief only has to name it.

```luau
local current = tools.app_read({app = "notes"})
return tools.agent_handoff({
    to = "atlas", key = "export-notes",
    brief = {title = "Export notes as CSV", criteria = {"One row per note"}},
    app = current.app.target.app,
})
```

## Worked examples

- `customers`: a customer list, sales pipeline, and daily follow-ups.
- `company`: heiko’s first page, which every team has as the app `company`. It shows what needs the person, who worked when, what is next and what was finished. Take its code for a page about work that leads with one sentence, and change the installed app when the person wants another first page.
- `team-console`: how to read and control the team live. Take its code for that, and lay out your own page for what the person asked. It subscribes to `reads` (`agents`, `notices`, `schedules`, `handoffs`, `issues`, `mcp`) and controls agents, notices and issues with returned `effects`.

Load an example from the skill in Codemode. Read the modules and tests, then adapt them to the workflow the person requested. If the person wants a reminder when follow-ups are due, publish the app first, then load the `due-follow-ups` program example that the `heiko-agents` skill describes in its guide to programs.

```luau
local example = tools.skill_example({ name = "heiko-apps", example = "customers" })
local draft = tools.workspace_read({ app = "customers" })
assert(not next(draft.files), "Resume the existing tracker instead")
draft.files = example.files
local saved = tools.workspace_save(draft)
local preview = tools.app_test(saved.revision)
assert(#preview.view.pages == 3)
local installed = tools.app_publish(saved.revision)
return { title = installed.view.title, pages = #installed.view.pages }
```

This starts an empty tracker. Resume an existing tracker with `workspace_read`. The example stays unchanged when you edit your copy.
