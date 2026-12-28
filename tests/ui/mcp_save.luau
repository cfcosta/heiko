-- Server entries stay in the editing window until a matching save completes.
local t = require("heiko").test
local ui = require("ui")
local click_btn = ui.click_button
local assert_btn_hittable = ui.assert_button_hittable
local assert_btn_absent = ui.assert_button_absent
local config = '{"url":"https://example.invalid/mcp"}'

local function field(app, kind)
	return assert(ui.find_by_id(app, "mcp-editor-" .. kind), "missing MCP " .. kind .. " input")
end

local function fill(app, kind, text)
	ui.click(app, field(app, kind).id)
	app:key("mod+a")
	app:key("backspace")
	if text ~= "" then app:type(text) end
end

local function submit(app, label, name)
	if label == "Save" then
		click_btn(app, "Save")
		t.equal(#app:take_events(), 0)
		click_btn(app, "Confirm save")
	else
		click_btn(app, label)
	end
	local events = app:take_events()
	t.equal(#events, 1)
	local save = events[1].PluginAct
	t.equal(save.plugin, "heiko-mcp")
	t.equal(save.action.name, name or "temp")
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
		click_btn(app, "Add a server")
		fill(app, "name", "temp")
		fill(app, "entry", "{")
		click_btn(app, "Save")
		app:assert_text("The entry is not valid JSON")
		t.equal(#app:take_events(), 0)

		fill(app, "entry", config)
		t.equal(#app:take_events(), 0, "MCP drafts stay off the shared event queue")
		local save = submit(app, "Save")
		app:assert_text("Saving")
		assert_btn_absent(app, "Save")
		assert_btn_absent(app, "Confirm save")
		t.equal(#app:take_events(), 0)
		finish(app, save, "Could not save settings")
		app:assert_text("Could not save settings")
		t.equal(field(app, "name").text, "temp")

		local retry = submit(app, "Retry save")
		t.equal(retry.action, save.action)
		t.equal(retry.request == save.request, false)
		finish(app, save)
		app:assert_text("Saving")
		finish(app, retry)
		click_btn(app, "Add a server")
		t.equal(field(app, "name").text, "")
		fill(app, "name", "discarded")
		fill(app, "entry", config)
		click_btn(app, "Cancel")
		click_btn(app, "Add a server")
		t.equal(field(app, "name").text, "")
	end)

	t.screen("#158 a cancelled pending Add leaves the next draft intact on " .. mode, function(app)
		app[mode](app)
		app:open("mcp")
		app:take_events()
		click_btn(app, "Add a server")
		fill(app, "name", "temp")
		fill(app, "entry", config)
		local save = submit(app, "Save")
		click_btn(app, "Cancel")
		click_btn(app, "Add a server")
		t.equal(field(app, "name").text, "")
		fill(app, "name", "newer")
		assert_btn_hittable(app, "Save")
		finish(app, save)
		t.equal(field(app, "name").text, "newer")
		assert_btn_hittable(app, "Save")
	end)
end

for _, kind in ipairs({ "add", "edit" }) do
	t.screen("#158 an edit after rejected retries goes back through Save and Confirm save on " .. kind, function(app)
		app:desktop()
		app:open("mcp")
		app:take_events()
		local name = kind == "edit" and "git" or "temp"
		if kind == "edit" then
			click_btn(app, "Edit git")
			app:assert_text("Edit server")
		else
			click_btn(app, "Add a server")
			fill(app, "name", "temp")
		end
		fill(app, "entry", config)

		local first = submit(app, "Save", name)
		t.equal(first.action.act, kind)
		finish(app, first, "Write failed")
		app:assert_text("Write failed")
		local retry = submit(app, "Retry save", name)
		t.equal(retry.action, first.action)
		t.equal(retry.request == first.request, false)
		finish(app, retry, "Write failed")
		assert_btn_hittable(app, "Retry save")

		fill(app, "entry", "{")
		assert_btn_absent(app, "Retry save")
		assert_btn_absent(app, "Confirm save")
		assert_btn_hittable(app, "Save")
		t.equal(#app:take_events(), 0)
		click_btn(app, "Save")
		app:assert_text("The entry is not valid JSON")
		assert_btn_absent(app, "Confirm save")
		t.equal(#app:take_events(), 0)

		fill(app, "entry", config)
		assert_btn_absent(app, "Retry save")
		local again = submit(app, "Save", name)
		t.equal(again.action, first.action)
		t.equal(again.request == first.request, false)
		t.equal(again.request == retry.request, false)
		app:assert_text("Saving")
	end)
end

t.screen_machine("#158 Add and Edit preserve the current draft across generated save histories", {
	init = function(draw, app)
		app:desktop()
		app:open("mcp")
		app:take_events()
		local edit = draw(t.gen.booleans())
		local function open_form()
			if edit then
				click_btn(app, "Edit git")
				app:assert_text("Edit server")
			else
				click_btn(app, "Add a server")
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
			-- An edit ends the retry: the edited draft is saved with Save.
			assert_btn_absent(m.app, "Retry save")
			click_btn(m.app, "Save")
			m.app:assert_text("The entry is not valid JSON")
			t.equal(#m.app:take_events(), 0)
			fill(m.app, "entry", m.entry)
			m.phase = "ready"
		end,
		submit = function(m)
			t.assume(m.phase == "ready" or m.phase == "rejected")
			if m.phase == "rejected" then
				click_btn(m.app, "Retry save")
			else
				click_btn(m.app, "Save")
				t.equal(#m.app:take_events(), 0)
				click_btn(m.app, "Confirm save")
			end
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
			assert_btn_absent(m.app, "Save")
			assert_btn_absent(m.app, "Confirm save")
			t.equal(#m.app:take_events(), 0)
		end,
		failed = function(m)
			t.assume(m.phase == "pending")
			finish(m.app, m.save, "Write failed")
			assert_btn_hittable(m.app, "Retry save")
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
			assert_btn_hittable(m.app, "Save")
			click_btn(m.app, "Cancel")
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
			click_btn(m.app, "Cancel")
			for _, event in ipairs(m.app:take_events()) do
				t.equal(event.PluginAct, nil)
			end
			t.equal(pcall(function() field(m.app, "entry") end), false)
			m.phase = "closed"
		end,
	},
}, { cases = 12 })

t.screen("MCP credentials and consent stay in the editing window", function(app)
	app:desktop()
	app:open("mcp")
	app:take_events()
	click_btn(app, "Add a server")
	fill(app, "name", "linear")
	fill(app, "entry", config)
	click_btn(app, "Save")
	app:assert_text("This server name is already in use")
	fill(app, "name", "temp")
	local canary = "hidden-77301"
	fill(app, "entry", '{"url":"https://example.invalid","headers":{"Authorization":"Bearer ' .. canary .. '"')
	click_btn(app, "Save")
	app:assert_text("The entry is not valid JSON")
	t.equal(string.find(json.encode(app:elements()), canary, 1, true), nil)
	fill(app, "entry", config)
	click_btn(app, "Save")
	assert_btn_hittable(app, "Confirm save")
	fill(app, "name", "changed")
	app:host_update({ Ui = {
		plugin = "heiko-mcp", key = "editor",
		value = { Open = { mode = { kind = "add" }, phase = { kind = "confirming", token = "remote", digest = "remote" } } },
	} })
	assert_btn_absent(app, "Confirm save")
	assert_btn_hittable(app, "Save")
	t.equal(#app:take_events(), 0)
	local save = submit(app, "Save", "changed")
	finish(app, save, "Authorization: Bearer " .. canary)
	app:assert_text("credential details redacted")
	t.equal(string.find(json.encode(app:elements()), canary, 1, true), nil)
end)
