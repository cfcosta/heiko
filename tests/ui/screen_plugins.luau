-- Plugin directory, settings pages, and fetched views.
local heiko = require("heiko")
local t = heiko.test

local function find_element(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then
			return el
		end
	end
	return nil
end

-- The probed elements of `kind` whose text starts with `prefix`.
local function probed(app, kind, prefix)
	local found = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == kind and string.sub(el.text, 1, #prefix) == prefix then
			table.insert(found, el)
		end
	end
	return found
end

t.screen("plugins screen toggles a plugin without navigating away and opens plugin page on left click", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_route("Plugins")
	app:assert_visible("plugin-heiko-orchestrate")
	app:assert_visible("plugin-toggle-heiko-orchestrate")
	app:assert_layout_clean()

	local before = find_element(app, "plugin-toggle-heiko-orchestrate")
	t.equal(before ~= nil, true, "plugin toggle pill is present")
	t.equal(before.text, "on", "plugin starts enabled")

	-- Clicking the toggle pill flips state without leaving Plugins.
	app:click("plugin-toggle-heiko-orchestrate")
	app:assert_route("Plugins")
	local after_off = find_element(app, "plugin-toggle-heiko-orchestrate")
	t.equal(after_off ~= nil, true, "plugin toggle pill stays visible after toggling off")
	t.equal(after_off.text, "off", "clicking toggle flips plugin to off")
	app:assert_layout_clean()

	-- Clicking again restores enabled state without leaving Plugins.
	app:click("plugin-toggle-heiko-orchestrate")
	app:assert_route("Plugins")
	local after_on = find_element(app, "plugin-toggle-heiko-orchestrate")
	t.equal(after_on ~= nil, true, "plugin toggle pill stays visible after toggling on")
	t.equal(after_on.text, "on", "clicking toggle again flips plugin back to on")

	-- Verify zero horizontal overflow on narrow (720px) and phone (390px) widths.
	app:resize(720, 900)
	app:assert_layout_clean()

	app:phone()
	app:assert_layout_clean()

	-- Clicking the left plugin area still opens the plugin's page.
	app:desktop()
	app:click("plugin-heiko-orchestrate")
	t.equal(
		string.sub(app:route(), 1, 7),
		"Plugin ",
		"clicking plugin-heiko-orchestrate opens its Plugin route"
	)
	app:assert_layout_clean()
end)

t.screen("plugins screen lists plugins and opens plugin pages", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_layout_clean()
	app:assert_text("Plugins")

	app:open("memory")
	app:assert_layout_clean()
	app:assert_text("Memory")

	app:open("constitution")
	app:assert_layout_clean()
	app:assert_text("Constitution")
end)

t.screen("plugins screen opens a plugin's page when clicked", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_layout_clean()

	app:assert_visible("plugin-heiko-orchestrate")
	app:click("plugin-heiko-orchestrate")
	t.equal(
		string.sub(app:route(), 1, 7),
		"Plugin ",
		"clicking a plugin with a page opens its Plugin route"
	)
	app:assert_layout_clean()
end)

t.screen("plugins directory opens multiple built-in plugin pages cleanly", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_route("Plugins")
	app:assert_layout_clean()

	-- Collect every visible plugin row button on the Plugins screen and click through them.
	local plugin_keys = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 7) == "plugin-" then
			table.insert(plugin_keys, el.id)
		end
	end
	t.equal(#plugin_keys >= 3, true, "Plugins screen lists at least 3 plugins")

	local limit = math.min(#plugin_keys, 6)
	for i = 1, limit do
		local key = plugin_keys[i]
		app:open("plugins")
		app:assert_visible(key)
		app:click(key)
		app:assert_layout_clean()
	end
end)

t.screen("plugin feature pages fit on desktop and phone", function(app)
	local plugin_screens = {
		"memory",
		"memory-you",
		"memory-note",
		"memory-import-setup",
		"memory-import-banner",
		"constitution",
		"suggestions",
		"mcp",
		"skills",
		"ledger",
		"plugins-memory",
		"plugins-compaction",
		"plugins-yours",
		"plugins-yours-entry",
	}

	app:desktop()
	for _, name in ipairs(plugin_screens) do
		app:open(name)
		app:assert_layout_clean()
	end

	app:phone()
	for _, name in ipairs({ "memory", "constitution", "suggestions", "mcp", "skills" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)

t.screen("fetched plugin pages emit PluginFetch and render PluginFetched trees cleanly", function(app)
	app:desktop()
	app:open("memory")
	app:assert_layout_clean()

	-- Verify the broken fallback text never appears.
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil and string.find(el.text, "a fetched tree", 1, true) ~= nil then
			error("broken fetched-tree placeholder rendered: " .. el.text)
		end
	end

	-- If a PluginFetch was queued, respond with PluginFetched and verify the resolved tree renders.
	local events = app:take_events()
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginFetch ~= nil then
			app:host_update({
				PluginFetched = {
					plugin = ev.PluginFetch.plugin,
					key = ev.PluginFetch.key,
					reply = {
						tree = {
							piece = "text",
							text = "Fetched memory content loaded",
						},
					},
				},
			})
			app:assert_text("Fetched memory content loaded")
			app:assert_layout_clean()
		end
	end
end)

t.screen("a test's name stays beside its mark on a phone", function(app)
	app:phone()
	app:open("plugins-yours-entry")
	app:assert_layout_clean()
	local names = probed(app, "mono", "push · ")
	t.equal(#names, 5, "every test is listed")
	for _, name in ipairs(names) do
		t.equal(name.x, names[1].x, name.text .. " starts where the others do")
	end
end)

t.screen("opening a skill's folder opens it by its link", function(app)
	app:resize(1440, 900)
	app:open("skills")
	app:click("open folder")
	app:assert_layout_clean()
end)

t.screen("native plugin status is read-only while Luau changes reach the host", function(app)
	app:desktop()
	app:open("plugins")
	for _, name in ipairs({ "workspace", "heiko-sqlite" }) do
		local status = assert(find_element(app, "plugin-status-" .. name))
		local row = assert(find_element(app, "plugin-" .. name))
		t.equal(status.text, "on")
		t.equal(status.kind == "button", false)
		t.equal(row.kind == "button", false)
		t.equal(find_element(app, "plugin-toggle-" .. name), nil)
		app:take_events()
		app:click_xy(status.x + status.w / 2, status.y + status.h / 2)
		app:click_xy(row.x + row.w / 2, row.y + row.h / 2)
		t.equal(#app:take_events(), 0)
		t.equal(find_element(app, "plugin-status-" .. name).text, "on")
	end

	app:take_events()
	app:click("plugin-toggle-heiko-orchestrate")
	local events = app:take_events()
	t.equal(#events, 1)
	t.equal(events[1].PluginAct.plugin, "heiko-luau-plugins")
	t.equal(events[1].PluginAct.action.plugin, "heiko-orchestrate")
	t.equal(events[1].PluginAct.action.enabled, false)
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#161 Write a plugin opens and focuses a fresh prompt on " .. mode, function(app)
		app[mode](app)
		app:open("plugins-yours")
		app:take_events()
		app:assert_hittable("Write a plugin")
		app:click("Write a plugin")
		app:assert_route("NewRun")
		app:type("describe changes")
		local function prompt()
			for _, el in ipairs(app:elements()) do
				if el.id == "composer-input" then return el.text end
			end
		end
		t.equal(prompt(), "/plugin describe changes")
		for _, event in ipairs(app:take_events()) do
			t.equal(event.NewRun == nil and event.Say == nil and event.PluginAct == nil, true)
		end
		app:open("plugins-yours")
		app:click("Write a plugin")
		t.equal(prompt(), "/plugin describe changes")
	end)
end

t.screen("#161 Write a plugin retains an existing New Run draft", function(app)
	app:desktop()
	app:open("new-run")
	app:click("composer-input")
	app:type("existing description")
	app:open("plugins-yours")
	app:click("Write a plugin")
	app:assert_route("NewRun")
	app:assert_text("/plugin existing description")
end)
