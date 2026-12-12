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

local provider_slot = "heiko.provider"
local chatgpt = "heiko-chatgpt"
local openrouter = "heiko-openrouter"
local alternate = "heiko-test-provider"
local function role_id(plugin)
	return "role:" .. provider_slot .. ":" .. plugin
end

local function publish_roles(app, names, title_policy)
	local empty = json.decode("[]")
	app:host_update({ Catalog = {
		agent = "coder",
		plugins = {
			{ name = chatgpt, description = "Provider", ui = true },
			{ name = openrouter, description = "Provider", ui = true },
			{ name = alternate, description = "Provider", ui = true },
		},
		slots = {{ name = provider_slot, candidates = if #names == 0 then empty else names }},
		plugin_data = if title_policy then {
			["heiko-luau-plugins"] = {
				plugins = {
					{ name = "alpha", description = "Title policy", standing = { state = "active" }, tests = empty, keeps_earlier = false },
					{ name = "beta", description = "Title policy", standing = { state = "active" }, tests = empty, keeps_earlier = false },
				},
				title_policy = title_policy,
			},
		} else nil,
		repos = empty, open_projects = empty, closed_runs = empty,
		store = { path = "", size = "", sample_query = "" },
		pull_requests = false, checkout = "Unknown",
		models = { options = empty, settings = { hidden = empty }, agents = empty,
			access = { label = "", signed_in = false } },
	} })
end

local function press_role(app, name)
	app:take_events()
	app:assert_hittable(role_id(name))
	app:click(role_id(name))
	local events = app:take_events()
	t.equal(#events, 1)
	local ui = events[1].Ui
	t.equal(ui.event, { plugin = "heiko.slots", key = provider_slot, value = name })
	t.equal(type(ui.class_a.stamp), "table")
	return ui.event
end

local function assert_roles(app, names, preferred)
	for _, plugin in ipairs({ chatgpt, openrouter, alternate }) do
		local elt = find_element(app, role_id(plugin))
		if #names >= 2 and table.find(names, plugin) then
			t.equal(elt.text, if plugin == preferred then plugin .. ", preferred" else plugin)
		else
			t.equal(elt, nil)
		end
	end
	app:assert_layout_clean()
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("plugin_role_choices " .. mode .. " syncs the chosen provider", function(app)
		app[mode](app)
		app:open("plugins")
		publish_roles(app, { chatgpt })
		assert_roles(app, { chatgpt }, chatgpt)
		publish_roles(app, { chatgpt, openrouter })
		assert_roles(app, { chatgpt, openrouter }, chatgpt)

		local echo = press_role(app, openrouter)
		app:host_update({ Ui = echo })
		publish_roles(app, { openrouter, chatgpt })
		assert_roles(app, { openrouter, chatgpt }, openrouter)
		publish_roles(app, { chatgpt, openrouter })
		app:open("repositories")
		app:open("plugins")
		assert_roles(app, { chatgpt, openrouter }, openrouter)
	end)
end

t.screen_property("plugin_role_choices follow the ordered membership model", function(draw, app)
	local g = t.gen
	app[if draw(g.booleans()) then "phone" else "desktop"](app)
	app:open("plugins")
	local names = { chatgpt, openrouter, alternate }
	local function generated_order()
		local order = {}
		local shift = draw(g.integers({ min = 0, max = 2 }))
		local count = draw(g.integers({ min = 0, max = 3 }))
		for i = 1, count do table.insert(order, names[1 + (i - 1 + shift) % 3]) end
		return order
	end
	local first = generated_order()
	publish_roles(app, first)
	assert_roles(app, first, first[1])
	local pick = nil
	if #first >= 2 then
		pick = first[draw(g.integers({ min = 1, max = #first }))]
		press_role(app, pick)
		assert_roles(app, first, pick)
	end
	local next_order = generated_order()
	publish_roles(app, next_order)
	assert_roles(app, next_order, if pick and table.find(next_order, pick) then pick else next_order[1])
end, { cases = 24 })

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("title_policy_picker " .. mode .. " commits only host-confirmed choices", function(app)
		app[mode](app)
		app:open("plugins")
		local function publish(candidates, effective, preferred)
			publish_roles(app, { chatgpt, openrouter }, {
				candidates = candidates, effective = effective, preferred = preferred,
			})
		end
		local function select(id, choice)
			app:take_events()
			app:assert_hittable(id)
			app:click(id)
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1].PluginAct.plugin, "heiko-luau-plugins")
			t.equal(events[1].PluginAct.action, { act = "set_title_policy", choice = choice })
		end
		local function preferred(name)
			t.equal(find_element(app, "title-policy:" .. name).text, name .. ", preferred")
			t.equal(find_element(app, role_id(chatgpt)).text, chatgpt .. ", preferred")
			app:assert_layout_clean()
		end

		publish({ "alpha", "beta" }, "alpha", nil)
		preferred("alpha")
		select("title-policy:beta", { kind = "select", package = "beta" })
		preferred("alpha")
		publish({ "beta", "alpha" }, "beta", "beta")
		preferred("beta")
		publish({ "alpha", "beta" }, "beta", "beta")
		app:open("repositories")
		app:open("plugins")
		preferred("beta")
		select("title-policy-reset", { kind = "reset" })
		preferred("beta")
		publish({ "alpha", "beta" }, "alpha", nil)
		preferred("alpha")

		publish({ "alpha" }, "alpha", nil)
		t.equal(find_element(app, "title-policy:beta"), nil)
		publish({ "alpha", "beta" }, "alpha", nil)
		select("title-policy:beta", { kind = "select", package = "beta" })
		-- A rejected save leaves host state as it was.
		publish({ "alpha", "beta" }, "alpha", nil)
		preferred("alpha")
		t.equal(find_element(app, "plugin-toggle-alpha").text, "on")
		t.equal(find_element(app, "plugin-toggle-beta").text, "on")
	end)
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
	local events = app:events()
	t.equal(#events, 1)
	local fetch = events[1].PluginFetch
	t.equal(fetch.plugin, "heiko-luau-plugins")
	t.equal(fetch.action.act, "page")
	t.equal(fetch.action.plugin, "heiko-memory")
	t.equal(app:take_events(), events)
	app:host_update({ PluginFetched = {
		plugin = fetch.plugin, key = fetch.key,
		reply = { tree = { piece = "text", text = "Fetched memory content loaded" } },
	} })
	app:assert_text("Fetched memory content loaded")
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)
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
