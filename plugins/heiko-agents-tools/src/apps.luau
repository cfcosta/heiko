-- The host binds the calling agent and resolves button arguments. A
-- generated app never gets the registry, credentials or a tool handle.
local author = require("author")
local object = author.object
local command = author.commands(require("heiko").cmd.agents.app)
local empty, strings, version = author.empty, author.files, author.version
local id = author.app
local target = object({ app = id, version = version }, { "app", "version" })
local revision = object({ app = id, stamp = author.stamp }, { "app", "stamp" })
local index = { type = "integer", minimum = 1 }

local text = { type = "string" }
local request = author.request
local files = object({ app = id, files = strings }, { "app", "files" })
local published = object({
	target = target,
	installation = version,
	view = { type = "object" },
	can_revert = { type = "boolean" },
}, { "target", "installation", "view", "can_revert" })
local listing = object({ target = target, title = text, can_revert = { type = "boolean" } }, { "target", "title", "can_revert" })

local pressed = object({
	target = target,
	installation = version,
	view = { type = "object" },
	can_revert = { type = "boolean" },
	changed = {
		type = "array",
		items = object({ page = text, record = text, title = text }, { "page", "record", "title" }),
	},
}, { "target", "installation", "view", "can_revert", "changed" })

local guide = [==[
Use app_list for installed apps and workspace_list for all app folders, including drafts. Use app_read({app=id}) to inspect the published source, target and current records. Keep the records and make sure the new view renders them.

Start or resume with local draft = tools.workspace_read({app=id}). Edit draft.files, keeping unrelated files and tests. Keep draft.revision intact. Save before testing and publishing.
local saved = tools.workspace_save(draft)
local preview = tools.app_test(saved.revision)
-- Check the preview and tests before activating.
return tools.app_publish(saved.revision)

Saving leaves the live app running. For unchanged files use draft.revision directly. Record edits leave your source revision intact. If the draft or installed code changes, read again, merge your edits, save and retest.

Every module must return a function or a table. Each file is Luau. Paths are relative to apps/<id>/. Put the entry in app.luau, sibling modules in <name>.luau and tests in tests/<suite>.luau. For a multi-page app keep app.luau as the entry that composes pages and routes actions. By default give each page its own module named after it. For example, apps/customers/ holds app.luau, customers.luau, pipeline.luau, follow-ups.luau and tests/. Load follow-ups.luau with require("follow-ups"). No filesystem, raw shell, or secret store access is available to the app. Every evaluation starts fresh. Return JSON tables and use array({}) for empty lists.
Export init(ctx), view(data, ctx) and update(data, action, args, fields, ctx). ctx.today is the host's local date as YYYY-MM-DD. Put daily = true next to title and pages for a view that changes with the date. The host will render it again at local midnight or after a restart without waking you.

Live harness reads: put reads = { ... } next to title and pages to subscribe to live host state, injected automatically into ctx on every view and update call without waking the agent. Supported read sources:
- "agents": ctx.agents array of {name, purpose, status, paused, error, used_today, daily_cap, grant_tokens, queued, last_at, last_line, model, effort, triggers, notices_count, scheduled_count, apps_count}
- "notices": ctx.notices array of {agent, id, at, kind, text, choices?, repo?}
- "schedules": ctx.schedules array of {agent, id, name, action, label, next, next_local, note}
- "handoffs": ctx.handoffs array of {sender, recipient, title, delivery}
- "issues": ctx.issues array of {owner, id, title, status, priority, kind, labels, updated}
- "memory": ctx.memory array of {owner, notes, edited}
- "mcp": ctx.mcp array of {name, state, tools, resources, error?}
- "models": ctx.models table {default, available}
- "repos": ctx.repos array of {agent, repositories, github}
Always guard live fields with `ctx.agents or {}` so tests running without live host data work cleanly.

Live harness actions (effects): update(data, action, args, fields, ctx) may return a second value — an array of up to 8 validated host effects: `return data, { { effect = "pause", agent = "writer" } }`. Effects execute atomically before data is saved; if any effect fails, the app rolls back and shows the error banner. Supported effects:
- {effect = "say", agent, text} — send a message to an agent's chat
- {effect = "pause", agent} / {effect = "resume", agent} — pause or resume an agent
- {effect = "command", agent, command, args?} — invoke an agent's declared /command
- {effect = "create_agent", name, purpose} — hire a new agent
- {effect = "configure_agent", agent, model?, effort?, daily_cap?} — update agent settings
- {effect = "allow_more", agent} — extend an agent's daily token allowance
- {effect = "answer_notice", agent, notice, answer} / {effect = "dismiss_notice", agent, notice} — answer or dismiss a notice
- {effect = "schedule", agent, plan} / {effect = "unschedule", agent, name} — manage agent schedules
- {effect = "notify", text} — post a notice from the app's owning agent
- {effect = "handoff", to, key, brief} — send a handoff to a teammate
- {effect = "issue_create", owner?, title, description?, criteria?} / {effect = "issue_update", owner?, issue, status} — create or triage local issues
- {effect = "memory_note", owner?, text} — record a memory note
- {effect = "mcp_call", tool, args?} — call an enabled MCP tool available to the owning agent
Start with an empty collection in init. Enter real records through the published app’s actions. Keep source and tests free of private records because a handoff shares those files. Updates and reverts reuse existing data. Provide defaults for missing fields and preserve unfamiliar fields when saving edits.
For an empty notes folder, set draft.files to tools.app_guide({}).example.files to start with a tested notebook.

The view has 1 to 12 named pages. On every editor page reused for different records, set record to a short stable string to keep drafts separate, e.g. {title = "Edit", record = "customer-" .. tostring(customer.id), body = form}. Omit record for a single stable form such as New customer.

Give every record you draw the same key: ui.card(children, {record = key}), ui.table(columns, rows, {records = {key, ...}}) with one key for each row, and record = key on a ui.timeline item. The person then sees which records you changed and goes from your step to the record and back. app_press returns the records it changed. A key is never private data. A person can point at records in a message to you: each one is an <about> line after the text, with its app, page, record key and name. Those are the records they mean.

Layout and text: ui.stack(children), ui.row(children), ui.card(children, {record?}), ui.heading(text), ui.text(text), ui.mono(text), ui.badge(text, hot?), ui.prose(markdown), ui.rule(), ui.empty(text), ui.code(lang, text), ui.progress(value, {label?, tone?}) (0-100), ui.alert(tone, text, title?). Tones are neutral, info, good, warn and bad.
Data and structure: ui.metric(label, value, {delta?, tone?}), ui.details(rows) (1-24 {label, value} pairs; value is text or a piece), ui.board(columns) (1-6 {title, badge?, items} columns), ui.disclosure(title, children, open?), ui.chart(kind, series, {title?, unit?}) (kind: bar, horizontal_bar, line; 1-24 finite {label, value, tone?} points), ui.timeline(items) (up to 40 {date, title, detail?, badge?, tone?, record?, children?} entries), ui.drawer(trigger, title, children, kind?), and ui.table(columnNames, rows, {sortable?, searchable?, records?}) with 1 to 8 columns.
Inputs and actions: ui.input(id, {placeholder?, initial?, multiline?, keep?, kind?, prefix?, suffix?}), ui.number(id, opts?) and ui.date(id, opts?) (YYYY-MM-DD), ui.choice(id, options, {label?, initial?, multi?, keep?}) (1-32 pill options), ui.select(id, options, {label?, initial?, multi?, keep?}) (1-32 dropdown options), ui.switch(label, detail?, on, action, args), ui.button(label, action, args, kind?, {confirm?}), and ui.map(piece, lift) to namespace or transform nested button/switch actions cleanly. Standard helpers: require("heiko").args (trim, need_string, opt_string, opt_bool, opt_int, string_list) and require("heiko").text (trim, cut, one_line). Button kinds are plain, primary and ghost; confirm prompts before submitting. Inputs and choices share unique ids and the 12-input page limit. Use initial to prefill an editable value; untouched fields use that value, including on app_press. Use keep for search terms you want to retain after a successful edit. A button or switch calls update with its own action and args and the page's field values. Only data returned by update is saved. Keep private data out of the view and its button arguments. For a person-initiated CSV download use ui.csv(label, action, args) and export(data, action, args, ctx). Return {columns = {"Name"}, rows = {{"Lea"}}}. Use text, number or boolean cells. Only the person picks a file destination. Limit the view to 512 pieces, 12 levels, 12 fields per page and 32 KiB. Page large lists. Keep data under 256 KiB.

Call app_press to use an existing button. Count pages and buttons from 1 in display order, including nested buttons. Refresh app_read after a stale button press. app_revert selects the previous code and keeps the current data.
]==]

local example = {
	app = "notes",
	files = {
		["app.luau"] = [==[
local ui = require("heiko").ui
return {
    init = function() return { notes = array({}) } end,
    update = function(data, action, args, fields)
        assert(action == "add")
        assert(fields.note and fields.note ~= "", "Enter a note")
        table.insert(data.notes, fields.note)
        return data
    end,
    view = function(data)
        return { title = "Notes", pages = {
            { title = "All", body = ui.stack({
                ui.input("note", {placeholder = "Note"}),
                ui.button("Add", "add", {}, "primary"),
                ui.card(data.notes),
            }) },
        } }
    end,
}
]==],
		["tests/notes.luau"] = [==[
local t = require("heiko").test
local app = require("app")
t.case("adds a note", function()
    local result = app.update(app.init(), "add", {}, {note="hello"})
    t.equal(result.notes[1], "hello")
end)
]==],
	},
}

return {
	target = target,
	checkout = command("checkout",
		"Load the app source and tests shared by a teammate. Pass the request from your handoff event. No private records are included.",
		object({ request = request }, { "request" }), files),
	propose = command("propose",
		"Test your revised files with fresh data and send one proposal back on an app handoff. Only the owner can publish it.",
		object({ request = request, files = strings, summary = author.summary }, { "request", "files", "summary" }),
		author.submitted),
	review = command("review",
		"Read the proposal for an app handoff you sent. Compare review.files with the current workspace draft. Merge approved edits into the current draft, then save, test and publish. The person can publish or dismiss it too. When published is true, it is already live.",
		object({ key = author.key }, { "key" }),
		object({ summary = text, outdated = {type="boolean"}, published = {type="boolean"}, app = id, files = strings }, { "summary", "outdated", "published", "app", "files" })),
	guide = {
		description = "Learn to build an interactive Luau app for this agent. Includes a working example and a test.",
		parameters = empty,
		output_schema = object({ guide = text, example = files }, { "guide", "example" }),
		call = function() return { guide = guide, example = example } end,
	},
	list = command("list", "List your installed applications and their current targets.", empty, { type = "array", items = listing }),
	read = command("read", "Read published files, app.target and current records. Use workspace_read for editable files, including unpublished changes.",
		object({ app = id }, { "app" }), object({ app = published, files = strings, data = {} }, { "app", "files", "data" })),
	test = command("test",
		"Pass the workspace revision to run tests and preview the app against current records without installing it.",
		revision, object({ view = { type = "object" }, tests = { type = "array", items = { type = "object" } } }, { "view", "tests" })),
	publish = command("publish",
		"Test and install your saved Luau app against the latest records. Pass saved.revision from workspace_save.",
		revision, published),
	press = command("press",
		"Press a visible app button by its one-based page and button positions. Supply text fields by id. Returns the app and the records that changed.",
		object({ target = target, page = index, button = index, fields = strings }, { "target", "page", "button" }), pressed),
	revert = command("revert", "Restore the previous program against current data.", target, published),
}
