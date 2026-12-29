-- The host binds the calling agent and resolves button arguments. A
-- generated app never gets the registry, credentials or a tool handle.
local author = require("author")
local object = author.object
local command = author.commands(require("heiko").cmd.agents.app)
local empty, strings, version = author.empty, author.files, author.version
local id = { type = "string", pattern = "^[a-z][a-z0-9-]{0,39}$" }
local target = object({ app = id, version = version }, { "app", "version" })
local candidate = object({ app = id, base = version, files = strings }, { "app", "files" })
local index = { type = "integer", minimum = 1 }

local text = { type = "string" }
local request = object({ sender = text, key = author.key }, { "sender", "key" })
local files = object({ app = id, files = strings }, { "app", "files" })
local published = object({
	target = target,
	installation = version,
	view = { type = "object" },
	can_revert = { type = "boolean" },
}, { "target", "installation", "view", "can_revert" })
local listing = object({ target = target, title = text, can_revert = { type = "boolean" } }, { "target", "title", "can_revert" })

local guide = [==[
Use app_list for installed apps and workspace_list for all app folders, including drafts. Use app_read({app=id}) to inspect the published source, target and current records. Keep the records and make sure the new view renders them.

Start or resume with local draft = tools.workspace_read({app=id}). Edit draft.change.files, keeping unrelated files and tests. Keep the stamp, app and base from that read. Save further edits to an unpublished draft before publishing:
local saved = tools.workspace_save(draft)
local preview = tools.app_test(saved.change)
-- Check the preview and tests before activating.
return tools.app_publish(saved.change)

Saving leaves the live app running. An unchanged draft can go straight to test and publish as draft.change. If the draft or live version changes, read the workspace again, merge your edits with the latest files, save and retest. Never retry by replacing only the stamp or base.

Every module must return a function or a table. Each file is Luau. Paths are relative to apps/<id>/. Put the entry in app.luau, sibling modules in <name>.luau and tests in tests/<suite>.luau. For a multi-page app keep app.luau as the entry that composes pages and routes actions. By default give each page its own module named after it. For example, apps/customers/ holds app.luau, customers.luau, pipeline.luau, follow-ups.luau and tests/. Load follow-ups.luau with require("follow-ups"). No filesystem, network, secrets or agent commands are available to the app. Every evaluation starts fresh. Return JSON tables and use array({}) for empty lists.
Export init(ctx), view(data, ctx) and update(data, action, args, fields, ctx). ctx.today is the host's local date as YYYY-MM-DD. Put daily = true next to title and pages for a view that changes with the date. The host will render it again at local midnight or after a restart without waking you.
Start with an empty collection in init. Enter real records through the published app’s actions. Keep source and tests free of private records because a handoff shares those files. Updates and reverts reuse existing data. Provide defaults for missing fields and preserve unfamiliar fields when saving edits.
For an empty notes folder, set draft.change.files to tools.app_guide({}).example.files to start with a tested notebook.

The view has 1 to 12 named pages. On every editor page reused for different records, set record to a short stable string to keep drafts separate, e.g. {title = "Edit", record = "customer-" .. tostring(customer.id), body = form}. Omit record for a single stable form such as New customer.

Use ui.text(text), ui.heading(text), ui.mono(text), ui.badge(text, hot?), ui.row(children), ui.stack(children), ui.card(children), ui.table(columnNames, rows) with up to eight columns, ui.input(id, {placeholder, initial, multiline, keep}) and ui.button(label, action, args, kind). Button kinds are plain, primary and ghost. Inputs have unique ids per page. Use initial to prefill an editable value. Untouched fields use that value, including on app_press. Use keep for search terms you want to retain after a successful edit. A button calls update with its own action and args and the page's text fields. Only data returned by update is saved. Keep private data out of the view and its button arguments. For a person-initiated CSV download use ui.csv(label, action, args) and export(data, action, args, ctx). Return {columns = {"Name"}, rows = {{"Lea"}}}. Use text, number or boolean cells. Only the person picks a file destination. Limit the view to 512 pieces, 12 levels, 12 fields per page and 32 KiB. Page large lists. Keep data under 256 KiB.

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
		object({ request = request, files = strings, summary = text }, { "request", "files", "summary" }),
		object({ submitted = {type="boolean"} }, { "submitted" })),
	review = command("review",
		"Read the proposal for an app handoff you sent. Compare change.files with workspace_read. Merge approved edits into the current draft, then save, test and publish.",
		object({ key = author.key }, { "key" }),
		object({ summary = text, outdated = {type="boolean"}, change = candidate }, { "summary", "outdated", "change" })),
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
		"Run the tests and preview the view without installing an app. Include base to preview against your current data.",
		candidate, object({ view = { type = "object" }, tests = { type = "array", items = { type = "object" } } }, { "view", "tests" })),
	publish = command("publish",
		"Test and install a complete Luau app. After editing a draft, pass the change returned by workspace_save. Keep its base for updates.",
		candidate, published),
	press = command("press",
		"Press a visible app button by its one-based page and button positions. Supply text fields by id.",
		object({ target = target, page = index, button = index, fields = strings }, { "target", "page", "button" }), published),
	revert = command("revert", "Restore the previous program against current data.", target, published),
}
