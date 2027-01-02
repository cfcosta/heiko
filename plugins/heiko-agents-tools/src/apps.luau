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
local files = object({ app = id, files = strings }, { "app", "files" })
local published = object({
	target = target,
	installation = version,
	view = { type = "object" },
	can_revert = { type = "boolean" },
}, { "target", "installation", "view", "can_revert" })
local listing = object({
	target = target,
	title = text,
	can_revert = { type = "boolean" },
	made_by = text,
	changed_by = text,
	changed_at = text,
}, { "target", "title", "can_revert", "made_by", "changed_by", "changed_at" })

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
Apps belong to no agent. Every agent reads, uses and changes the same apps, and so does the person. Use app_list for installed apps with who made and last changed each one, and workspace_list for all app folders, including drafts. Before building a new app, check whether one already keeps those records.
 Use app_read({app=id}) to inspect the published source, target and current records. Keep the records and make sure the new view renders them.

Start or resume with local draft = tools.workspace_read({app=id}). Edit draft.files, keeping unrelated files and tests. Keep draft.revision intact. Save before testing and publishing.
local saved = tools.workspace_save(draft)
local preview = tools.app_test(saved.revision)
-- Check the preview and tests before activating.
return tools.app_publish(saved.revision)

Saving leaves the live app running. For unchanged files use draft.revision directly. Record edits leave your source revision intact. Another agent can edit the same app: if the draft or installed code changes, read again, merge your edits with theirs, save and retest. A published change is live at once for everyone. When it was a mistake, app_revert brings the version before it back.

Every module must return a function or a table. Each file is Luau. Paths are relative to apps/<id>/. Put the entry in app.luau, sibling modules in <name>.luau and tests in tests/<suite>.luau. For a multi-page app keep app.luau as the entry that composes pages and routes actions. By default give each page its own module named after it. For example, apps/customers/ holds app.luau, customers.luau, pipeline.luau, follow-ups.luau and tests/. Load follow-ups.luau with require("follow-ups"). No filesystem, raw shell, or secret store access is available to the app. Every evaluation starts fresh. Return JSON tables and use array({}) for empty lists.
Export init(ctx), view(data, ctx) and update(data, action, args, fields, ctx). ctx.today is the host's local date as YYYY-MM-DD. Put daily = true next to title and pages for a view that changes with the date. The host will render it again at local midnight or after a restart without waking you.

Live harness reads: put reads = { ... } next to title and pages to subscribe to live host state, injected automatically into ctx on every view and update call without waking the agent. Supported read sources:
- "agents": ctx.agents array of {name, purpose, status, paused, error, used_today, daily_cap, grant_tokens, queued, last_at, last_line, model, effort, triggers, notices_count, scheduled_count}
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
An app acts in its own name, whoever presses the button. Only the person can press a button that returns resume, create_agent, configure_agent, allow_more, answer_notice or dismiss_notice: app_press refuses it.
- {effect = "say", agent, text} — send a message from the app to an agent
- {effect = "pause", agent} / {effect = "resume", agent} — pause or resume an agent
- {effect = "command", agent, command, args?} — invoke an agent's declared /command
- {effect = "create_agent", name, purpose} — hire a new agent
- {effect = "configure_agent", agent, model?, effort?, daily_cap?} — update agent settings
- {effect = "allow_more", agent} — extend an agent's daily token allowance
- {effect = "answer_notice", agent, notice, answer} / {effect = "dismiss_notice", agent, notice} — answer or dismiss a notice
- {effect = "schedule", agent, plan} / {effect = "unschedule", agent, name} — manage agent schedules
- {effect = "notify", text} — leave a line in the app's chat that waits for the person
- {effect = "handoff", to, key, brief} — hand work from the app to an agent; its reply arrives in the app's chat
- {effect = "issue_create", owner, title, description?, criteria?} / {effect = "issue_update", owner, issue, status} — create or triage a local issue of the agent named in owner
- {effect = "memory_note", owner, text} — record a memory note for that agent
- {effect = "mcp_call", tool, args?} — call a connected MCP tool. The person allows each server for each app. The first call of a new server fails and asks the person in the app.
Start with an empty collection in init. Enter real records through the published app’s actions. Keep records out of source and tests. Updates and reverts reuse existing data. Provide defaults for missing fields and preserve unfamiliar fields when saving edits.
For an empty notes folder, set draft.files to tools.app_guide({}).example.files to start with a tested notebook.

The view has 1 to 12 named pages. On every editor page reused for different records, set record to a short stable string to keep drafts separate, e.g. {title = "Edit", record = "customer-" .. tostring(customer.id), body = form}. Omit record for a single stable form such as New customer.

Give every record you draw the same key: ui.card(children, {record = key}), ui.table(columns, rows, {records = {key, ...}}) with one key for each row, and record = key on a ui.timeline item. The person then sees which records you changed and goes from your step to the record and back. app_press returns the records it changed. A key is never private data. A person can point at records in a message to you: each one is an <about> line after the text, with its app, page, record key and name. Those are the records they mean.

Layout and text: ui.stack(children), ui.row(children), ui.card(children, {record?}), ui.heading(text), ui.text(text), ui.mono(text), ui.badge(text, hot?), ui.prose(markdown), ui.rule(), ui.empty(text), ui.code(lang, text), ui.progress(value, {label?, tone?}) (0-100), ui.alert(tone, text, title?). Tones are neutral, info, good, warn and bad.
Data and structure: ui.metric(label, value, {delta?, tone?}), ui.details(rows) (1-24 {label, value} pairs; value is text or a piece), ui.board(columns) (1-6 {title, badge?, items} columns), ui.disclosure(title, children, open?), ui.chart(kind, series, {title?, unit?}) (kind: bar, horizontal_bar, line; 1-24 finite {label, value, tone?} points), ui.timeline(items) (up to 40 {date, title, detail?, badge?, tone?, record?, children?} entries), ui.drawer(trigger, title, children, kind?), and ui.table(columnNames, rows, {sortable?, searchable?, records?}) with 1 to 8 columns.
Inputs and actions: ui.input(id, {placeholder?, initial?, multiline?, keep?, kind?, prefix?, suffix?}), ui.number(id, opts?) and ui.date(id, opts?) (YYYY-MM-DD), ui.choice(id, options, {label?, initial?, multi?, keep?}) (1-32 pill options), ui.select(id, options, {label?, initial?, multi?, keep?}) (1-32 dropdown options), ui.switch(label, detail?, on, action, args), ui.button(label, action, args, kind?, {confirm?}), and ui.map(piece, lift) to namespace or transform nested button/switch actions cleanly. Standard helpers: require("heiko").args (trim, need_string, opt_string, opt_bool, opt_int, string_list) and require("heiko").text (trim, cut, one_line). Button kinds are plain, primary and ghost; confirm prompts before submitting. Inputs and choices share unique ids and the 12-input page limit. Use initial to prefill an editable value; untouched fields use that value, including on app_press. Use keep for search terms you want to retain after a successful edit. A button or switch calls update with its own action and args and the page's field values. Only data returned by update is saved. Keep private data out of the view and its button arguments. For a person-initiated CSV download use ui.csv(label, action, args) and export(data, action, args, ctx). Return {columns = {"Name"}, rows = {{"Lea"}}}. Use text, number or boolean cells. Only the person picks a file destination. Limit the view to 512 pieces, 12 levels, 12 fields per page and 32 KiB. Page large lists. Keep data under 256 KiB.

Each app has one chat, where the person and every agent write. Read it with app_chat before you change an app that others work on, to learn why it is the way it is. In that chat, write @name to let another agent answer after you. Say what you changed in one or two lines: the chat already shows each new version.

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
	guide = {
		description = "Learn to build an interactive Luau app. Includes a working example and a test.",
		parameters = empty,
		output_schema = object({ guide = text, example = files }, { "guide", "example" }),
		call = function() return { guide = guide, example = example } end,
	},
	list = command("list", "List every installed app with its current target, who made it and who changed it last.", empty, { type = "array", items = listing }),
	read = command("read", "Read published files, app.target and current records. Use workspace_read for editable files, including unpublished changes.",
		object({ app = id }, { "app" }), object({ app = published, files = strings, data = {} }, { "app", "files", "data" })),
	test = command("test",
		"Pass the workspace revision to run tests and preview the app against current records without installing it.",
		revision, object({ view = { type = "object" }, tests = { type = "array", items = { type = "object" } } }, { "view", "tests" })),
	publish = command("publish",
		"Test and install the saved Luau app against the latest records. It is live at once for everyone. Pass saved.revision from workspace_save.",
		revision, published),
	press = command("press",
		"Press a visible app button by its one-based page and button positions. Supply text fields by id. Returns the app and the records that changed.",
		object({ target = target, page = index, button = index, fields = strings }, { "target", "page", "button" }), pressed),
	chat = command("chat",
		"Read the newest messages of an app's chat, oldest first. Pass the number of the first one as before to read further back.",
		object({ app = id, before = index }, { "app" }),
		{
			type = "array",
			items = object(
				{ number = index, at = text, by = text, name = text, text = text },
				{ "number", "at", "by", "text" }
			),
		}),
	revert = command("revert", "Undo: bring the version before this one back, with the current records.", target, published),
}
