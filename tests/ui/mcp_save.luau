-- Server entries stay in the editing window until a matching save completes.
local t = require("heiko").test
local config = '{"url":"https://example.invalid/mcp"}'

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function field(app, kind)
	local prefix = "plugin-input-heiko-mcp-mcp-" .. kind .. "."
	for _, el in ipairs(app:elements()) do
		if string.sub(el.id, 1, #prefix) == prefix then return el end
	end
	error("missing MCP " .. kind .. " input")
end

local function fill(app, kind, text)
	local input = field(app, kind)
	click(app, input.id)
	for _ = 1, #input.text do app:key("right") end
	for _ = 1, #input.text do app:key("backspace") end
	if text ~= "" then app:type(text) end
end

local function submit(app, label)
	click(app, label)
	local events = app:take_events()
	t.equal(#events, 1)
	local save = events[1].PluginAct
	t.equal(save.plugin, "heiko-mcp")
	t.equal(save.action.name, "temp")
	t.equal(save.action.entry, { url = "https://example.invalid/mcp" })
	t.equal(type(save.request), "string")
	return save
end

local function finish(app, save, error)
	app:host_update({ PluginActionFinished = {
		plugin = save.plugin, request = save.request, error = error,
	} })
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#158 MCP retains rejected Add on " .. mode, function(app)
		app[mode](app)
		app:open("mcp")
		app:take_events()
		click(app, "Add a server")
		fill(app, "name", "temp")
		fill(app, "entry", "{")
		click(app, "Save")
		app:assert_text("The entry is not JSON")
		t.equal(#app:take_events(), 0)

		fill(app, "entry", config)
		t.equal(#app:take_events(), 0, "MCP drafts stay off the shared event queue")
		local save = submit(app, "Save")
		app:assert_text("Saving")
		t.equal(pcall(function() app:assert_hittable("Save") end), false)
		t.equal(#app:take_events(), 0)
		finish(app, save, "Could not save settings")
		app:assert_text("Could not save settings")
		t.equal(field(app, "entry").text, config)
		t.equal(field(app, "name").text, "temp")

		local retry = submit(app, "Retry save")
		t.equal(retry.action, save.action)
		t.equal(retry.request == save.request, false)
		finish(app, save)
		app:assert_text("Saving")
		t.equal(field(app, "entry").text, config)
		finish(app, retry)
		click(app, "Add a server")
		t.equal(field(app, "entry").text, "")
		t.equal(field(app, "name").text, "")
		fill(app, "entry", config)
		click(app, "Cancel")
		click(app, "Add a server")
		t.equal(field(app, "entry").text, "")
	end)

	t.screen("#158 a cancelled pending Add leaves the next draft intact on " .. mode, function(app)
		app[mode](app)
		app:open("mcp")
		app:take_events()
		click(app, "Add a server")
		fill(app, "name", "temp")
		fill(app, "entry", config)
		local save = submit(app, "Save")
		click(app, "Cancel")
		click(app, "Add a server")
		t.equal(field(app, "entry").text, "")
		fill(app, "name", "newer")
		app:assert_text("Saving")
		finish(app, save)
		t.equal(field(app, "name").text, "newer")
		t.equal(field(app, "entry").text, "")
		app:assert_hittable("Save")
	end)
end

t.screen("#158 MCP save replies are isolated by project", function(app)
	app:desktop()
	app:open("mcp")
	app:take_events()
	click(app, "Add a server")
	fill(app, "name", "temp")
	fill(app, "entry", config)
	local save = submit(app, "Save")
	app:open("new-run")
	click(app, "project-docbert")
	app:open("mcp")
	click(app, "Add a server")
	t.equal(field(app, "name").text, "")
	fill(app, "name", "docbert")
	finish(app, save, "Could not save settings")
	t.equal(field(app, "name").text, "docbert")
	t.equal(pcall(function() app:assert_hittable("Retry save") end), false)
	app:open("new-run")
	click(app, "project-heiko-agent")
	app:open("mcp")
	t.equal(field(app, "name").text, "temp")
	t.equal(field(app, "entry").text, config)
	app:assert_hittable("Retry save")
end)

t.screen_machine("#158 Add and Edit preserve the current draft across generated save histories", {
	init = function(draw, app)
		app:desktop()
		app:open("mcp")
		app:take_events()
		local edit = draw(t.gen.booleans())
		local function open_form()
			if edit then
				for _, el in ipairs(app:elements()) do
					if el.kind == "button" and el.text == "Edit" then
						click(app, el.id)
						break
					end
				end
				app:assert_text("Edit server")
			else
				click(app, "Add a server")
				fill(app, "name", "temp")
			end
			fill(app, "entry", config)
		end
		open_form()
		return { app = app, kind = edit and "edit" or "add", entry = config, phase = "ready", open_form = open_form }
	end,
	steps = 8,
	rules = {
		invalid = function(m)
			t.assume(m.phase == "ready" or m.phase == "rejected")
			fill(m.app, "entry", "{")
			click(m.app, m.phase == "rejected" and "Retry save" or "Save")
			m.app:assert_text("The entry is not JSON")
			t.equal(#m.app:take_events(), 0)
			fill(m.app, "entry", m.entry)
		end,
		submit = function(m)
			t.assume(m.phase == "ready" or m.phase == "rejected")
			click(m.app, m.phase == "rejected" and "Retry save" or "Save")
			local events = m.app:take_events()
			t.equal(#events, 1)
			local save = events[1].PluginAct
			t.equal(save.action.act, m.kind)
			t.equal(save.action.name, m.kind == "edit" and "git" or "temp")
			t.equal(save.action.entry, { url = "https://example.invalid/mcp" })
			if m.save then
				t.equal(save.action, m.save.action)
				t.equal(save.request == m.save.request, false)
			end
			m.save = save
			m.phase = "pending"
		end,
		repeat_save = function(m)
			t.assume(m.phase == "pending")
			t.equal(pcall(function() m.app:assert_hittable("Save") end), false)
			t.equal(#m.app:take_events(), 0)
		end,
		failed = function(m)
			t.assume(m.phase == "pending")
			finish(m.app, m.save, "Write failed")
			t.equal(field(m.app, "entry").text, m.entry)
			m.phase = "rejected"
		end,
		success = function(m)
			t.assume(m.phase == "pending")
			finish(m.app, m.save)
			t.equal(pcall(function() field(m.app, "entry") end), false)
			m.phase = "closed"
		end,
		edit_during_save = function(m)
			t.assume(m.phase == "pending")
			local newer = '{"url":"https://example.invalid/newer"}'
			fill(m.app, "entry", newer)
			finish(m.app, m.save)
			t.equal(field(m.app, "entry").text, newer)
			click(m.app, "Cancel")
			m.app:take_events()
			m.phase = "closed"
		end,
		reopen = function(m)
			t.assume(m.phase == "closed")
			m.open_form()
			m.save = nil
			m.phase = "ready"
		end,
		cancel = function(m)
			t.assume(m.phase == "ready" or m.phase == "rejected")
			click(m.app, "Cancel")
			for _, event in ipairs(m.app:take_events()) do
				t.equal(event.PluginAct, nil)
			end
			t.equal(pcall(function() field(m.app, "entry") end), false)
			m.phase = "closed"
		end,
	},
}, { cases = 12 })
