-- The host binds the calling agent and resolves button arguments. A
-- generated app never gets the registry, credentials or a tool handle.
local heiko = require("heiko")

local function object(properties, required)
	return { type = "object", properties = properties, required = required, additionalProperties = false }
end

local id = { type = "string", pattern = "^[a-z][a-z0-9-]{0,39}$" }
local version = { type = "string", description = "The exact version in the last target returned by the host." }
local target = object({ app = id, version = version }, { "app", "version" })
local strings = { type = "object", additionalProperties = { type = "string" } }
local index = { type = "integer", minimum = 1 }
local empty = object({}, array({}))

local text = { type = "string" }
local files = object({ app = id, files = strings }, { "app", "files" })
local published = object({
	target = target,
	installation = version,
	view = { type = "object" },
	can_revert = { type = "boolean" },
}, { "target", "installation", "view", "can_revert" })
local listing = object({ target = target, title = text, can_revert = { type = "boolean" } }, { "target", "title", "can_revert" })

local function command(op, description, parameters, result)
	return {
		description = description,
		parameters = parameters,
		output_schema = result or published,
		call = function(args)
			local request = table.clone(args)
			request.op = op
			return heiko.await(heiko.cmd.agents.app(request))
		end,
	}
end

local guide = [==[
Build a persistent app in your own workspace. Use app_list first. Use app_read for the current files, data and app.target. Write a complete set of files and call app_publish. Omit base for a new id. For an edit set base to app.target.version. The new view must render the existing data. Never reset the user's data to change the layout.

Each file is Luau. Put the entry in src/app.luau, modules in src/<name>.luau and tests in tests/<name>.luau. Require siblings by name. The host creates the manifest. No filesystem, network, secrets or agent commands are available to the app. Every evaluation starts fresh. Return JSON tables and use array({}) for empty lists.
Export init(ctx), view(data, ctx) and update(data, action, args, fields, ctx). ctx.today is the host's local date as YYYY-MM-DD. Put daily = true next to title and pages for a view that changes with the date. The host will render it again at local midnight or after a restart without waking you.
Pass the example to app_publish to install a starter app with a test.

The view has 1 to 12 named pages. Use ui.text(text), ui.heading(text), ui.mono(text), ui.badge(text, hot?), ui.row(children), ui.stack(children), ui.card(children), ui.table(columnNames, rows) with up to eight columns, ui.input(id, {placeholder, initial, multiline, keep}) and ui.button(label, action, args, kind). Button kinds are plain, primary and ghost. Inputs have unique ids per page. Use initial to prefill an editable value. Untouched fields use that value, including on app_press. Use keep for search terms you want to retain after a successful edit. A button calls update with its own action and args and the page's text fields. Only data returned by update is saved. Keep private data out of the view and its button arguments. Limit the view to 512 pieces, 12 levels, 12 fields per page and 32 KiB. Page large lists. Keep data under 256 KiB.

Call app_press to use an existing button. Count pages and buttons from 1 in display order, including nested buttons. Refresh app_read after a stale edit. app_revert selects the previous code and keeps the current data.
]==]

local example = {
	app = "notes",
	files = {
		["src/app.luau"] = [==[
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
	guide = {
		description = "Learn to build an interactive Luau app for this agent. Includes a working example and a test.",
		parameters = empty,
		output_schema = object({ guide = text, example = files }, { "guide", "example" }),
		call = function() return { guide = guide, example = example } end,
	},
	list = command("list", "List your installed applications and their current targets.", empty, { type = "array", items = listing }),
	read = command("read", "Read one of your apps. Returns { app, files, data }. Use app.target for edits.",
		object({ app = id }, { "app" }), object({ app = published, files = strings, data = {} }, { "app", "files", "data" })),
	publish = command("publish",
		"Test and install a complete Luau app. Call app_guide for the contract. Supply base only for updates. Returns the live app.",
		object({ app = id, base = version, files = strings }, { "app", "files" })),
	press = command("press",
		"Press a visible app button by its one-based page and button positions. Supply text fields by id.",
		object({ target = target, page = index, button = index, fields = strings }, { "target", "page", "button" })),
	revert = command("revert", "Restore the previous program against current data.", target),
}
