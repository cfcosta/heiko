-- Plugin directory, settings pages, and fetched views.
local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local probed = ui.probed

local provider_slot = "heiko.provider"
local chatgpt = "heiko-chatgpt"
local openrouter = "heiko-openrouter"
local alternate = "heiko-test-provider"

local function directory_button(app, name)
	return ui.find_button(app, name, 244) or ui.find_button(app, name)
end

local function choice_button(app, name)
	local preferred = ui.find_button(app, name .. ", preferred")
	if preferred ~= nil then
		return preferred
	end
	return ui.find_button(app, name)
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
		repos = empty,
		store = { path = "", size = "", sample_query = "" },
		pull_requests = false,
		models = { options = empty, settings = { hidden = empty }, agents = empty,
			access = { label = "", signed_in = false } },
	} })
end

local function press_role(app, name)
	app:take_events()
	local btn = assert(choice_button(app, name), "missing role choice button for " .. name)
	app:assert_hittable(btn.id)
	app:click(btn.id)
	local events = app:take_events()
	t.equal(#events, 1)
	local ev = events[1].Ui
	t.equal(ev.event, { plugin = "heiko.slots", key = provider_slot, value = name })
	t.equal(type(ev.class_a.stamp), "table")
	return ev.event
end

local function assert_roles(app, names, preferred)
	for _, plugin in ipairs({ chatgpt, openrouter, alternate }) do
		local elt = choice_button(app, plugin)
		if #names >= 2 and table.find(names, plugin) then
			t.equal(elt ~= nil, true, "role choice present for " .. plugin)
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
		app:resize(if mode == "desktop" then 1440 else 390, 1400)
		app:open("plugins")
		local function publish(candidates, effective, preferred)
			publish_roles(app, { chatgpt, openrouter }, {
				candidates = candidates, effective = effective, preferred = preferred,
			})
		end
		local function title_choice_button(name)
			local disable_alpha = ui.find_button(app, "Disable alpha")
			local cutoff_y = if disable_alpha ~= nil then disable_alpha.y else math.huge
			for _, el in ipairs(app:elements()) do
				if el.kind == "button"
					and el.y < cutoff_y
					and (el.text == name or el.text == name .. ", preferred")
				then
					return el
				end
			end
			return nil
		end
		local function select(label, choice)
			app:take_events()
			local btn = if label == "Reset to default"
				then ui.find_button(app, label)
				else title_choice_button(label)
			assert(btn ~= nil, "missing button " .. label)
			app:assert_hittable(btn.id)
			app:click(btn.id)
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1].PluginAct.plugin, "heiko-luau-plugins")
			t.equal(events[1].PluginAct.action, { act = "set_title_policy", choice = choice })
		end
		local function preferred(name)
			local title_btn = assert(title_choice_button(name), "missing title policy button " .. name)
			t.equal(title_btn.text, name .. ", preferred")
			local role_btn = assert(choice_button(app, chatgpt), "missing chatgpt role button")
			t.equal(role_btn.text, chatgpt .. ", preferred")
			app:assert_layout_clean()
		end

		publish({ "alpha", "beta" }, "alpha", nil)
		preferred("alpha")
		select("beta", { kind = "select", package = "beta" })
		preferred("alpha")
		publish({ "beta", "alpha" }, "beta", "beta")
		preferred("beta")
		publish({ "alpha", "beta" }, "beta", "beta")
		app:open("repositories")
		app:open("plugins")
		preferred("beta")
		select("Reset to default", { kind = "reset" })
		preferred("beta")
		publish({ "alpha", "beta" }, "alpha", nil)
		preferred("alpha")

		publish({ "alpha" }, "alpha", nil)
		t.equal(title_choice_button("beta"), nil)
		publish({ "alpha", "beta" }, "alpha", nil)
		select("beta", { kind = "select", package = "beta" })
		-- A rejected save leaves host state as it was.
		publish({ "alpha", "beta" }, "alpha", nil)
		preferred("alpha")
		t.equal(ui.find_button(app, "Disable alpha") ~= nil, true)
		t.equal(ui.find_button(app, "Disable beta") ~= nil, true)
	end)
end

t.screen("plugins screen toggles a plugin without navigating away and opens plugin page on left click", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_route("Plugins")
	t.equal(directory_button(app, "heiko-agents-file") ~= nil, true, "heiko-agents-file row is visible")
	t.equal(ui.find_button(app, "Disable heiko-agents-file") ~= nil, true, "plugin starts enabled")
	app:assert_layout_clean()

	-- Clicking the toggle pill flips state without leaving Plugins.
	ui.click_button(app, "Disable heiko-agents-file")
	app:assert_route("Plugins")
	t.equal(ui.find_button(app, "Enable heiko-agents-file") ~= nil, true, "clicking toggle flips plugin to off")
	app:assert_layout_clean()

	-- Clicking again restores enabled state without leaving Plugins.
	ui.click_button(app, "Enable heiko-agents-file")
	app:assert_route("Plugins")
	t.equal(ui.find_button(app, "Disable heiko-agents-file") ~= nil, true, "clicking toggle again flips plugin back to on")

	-- Verify zero horizontal overflow on narrow (720px) and phone (390px) widths.
	app:resize(720, 900)
	app:assert_layout_clean()

	app:phone()
	app:assert_layout_clean()

	-- Clicking the left plugin area still opens the plugin's page.
	app:desktop()
	ui.click(app, directory_button(app, "heiko-agents-file").id)
	t.equal(
		string.sub(app:route(), 1, 7),
		"Plugin ",
		"clicking heiko-agents-file opens its Plugin route"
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
end)

t.screen("plugins screen opens a plugin's page when clicked", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_layout_clean()

	local btn = assert(directory_button(app, "heiko-agents-file"), "missing heiko-agents-file button")
	ui.click(app, btn.id)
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
	local plugin_labels = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button"
			and el.x >= 244
			and el.text ~= "Write a plugin"
			and string.sub(el.text, 1, 8) ~= "Disable "
			and string.sub(el.text, 1, 7) ~= "Enable "
			and el.text ~= "Reset to default"
		then
			table.insert(plugin_labels, el.text)
		end
	end
	t.equal(#plugin_labels >= 3, true, "Plugins screen lists at least 3 plugins")

	local limit = math.min(#plugin_labels, 6)
	for i = 1, limit do
		local label = plugin_labels[i]
		app:open("plugins")
		local btn = assert(directory_button(app, label), "missing plugin button " .. label)
		ui.click(app, btn.id)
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
		"suggestions",
		"mcp",
		"skills",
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
	for _, name in ipairs({ "memory", "suggestions", "mcp", "skills" }) do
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
	t.equal(fetch.query.view, "page")
	t.equal(fetch.query.plugin, "heiko-memory")
	t.equal(fetch.query.scope, { owner = "personal" })
	t.equal(fetch.query.params.project, nil)
	t.equal(app:take_events(), events)
	app:host_update({ PluginFetched = {
		plugin = fetch.plugin, key = fetch.key,
		reply = { Ok = { tree = "plan", root = { piece = "text", text = "Fetched memory content loaded" } } },
	} })
	app:assert_text("Fetched memory content loaded")
	app:assert_layout_clean()
	t.equal(#app:take_events(), 0)

	app:open("memory-you")
	local global = app:take_events()[1].PluginFetch
	t.equal(global.query.scope, "app")
	t.equal(global.query.params, fetch.query.params)
	t.equal(global.key ~= fetch.key, true, "the page cache is scoped to the owner")
end)

t.screen("a test's name stays beside its mark on a phone", function(app)
	app:phone()
	app:open("plugins-yours-entry")
	app:assert_layout_clean()
	local names = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.find(el.text, " · push · ", 1, true) ~= nil then
			table.insert(names, el)
		end
	end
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
		local row = ui.find_element(app, function(el)
			return el.text == name and el.x >= 244
		end)
		t.equal(row ~= nil, true, "native plugin row is listed: " .. name)
		t.equal(row.kind == "button", false, "native plugin row is not clickable: " .. name)
		t.equal(ui.find_button(app, "Disable " .. name), nil)
		t.equal(ui.find_button(app, "Enable " .. name), nil)
		app:take_events()
		app:click_xy(row.x + row.w / 2, row.y + row.h / 2)
		t.equal(#app:take_events(), 0)
	end

	app:take_events()
	ui.click_button(app, "Disable heiko-agents-file")
	local events = app:take_events()
	t.equal(#events, 1)
	t.equal(events[1].PluginAct.plugin, "heiko-luau-plugins")
	t.equal(events[1].PluginAct.action.plugin, "heiko-agents-file")
	t.equal(events[1].PluginAct.action.enabled, false)
end)

local function open_plugins_yours_writable(app)
	local empty = json.decode("[]")
	app:open("plugins-yours")
	app:host_update({ Catalog = {
		agent = "coder",
		plugins = {
			{ name = "heiko-luau-plugins", description = "Luau plugins", ui = true },
		},
		slots = empty,
		owners = fixtures.owners({
			{ id = "personal", name = "Personal" },
		}),
		plugin_data = {
			["heiko-luau-plugins"] = {
				source = "heiko-plugins",
				plugins = {
					{
						name = "commit-style",
						description = "Checks commit messages match conventional commits.",
						version = "0.1.0",
						standing = { state = "active" },
						keeps_earlier = false,
						tests = empty,
					},
				},
			},
		},
		repos = { { id = "heiko-plugins", name = "heiko-plugins", kind = "plugins", path = "/plugins" } },
		store = { path = "", size = "", sample_query = "" },
		pull_requests = false,
		models = { options = empty, settings = { hidden = empty }, agents = empty,
			access = { label = "", signed_in = false } },
	} })
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#161 Write a plugin opens and focuses a fresh prompt on " .. mode, function(app)
		app[mode](app)
		open_plugins_yours_writable(app)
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
		open_plugins_yours_writable(app)
		app:click("Write a plugin")
		t.equal(prompt(), "/plugin describe changes")
	end)
end

t.screen("#161 Write a plugin retains an existing New Run draft", function(app)
	app:desktop()
	app:open("new-run")
	app:click("composer-input")
	app:type("existing description")
	open_plugins_yours_writable(app)
	app:click("Write a plugin")
	app:assert_route("NewRun")
	app:assert_text("/plugin existing description")
end)
