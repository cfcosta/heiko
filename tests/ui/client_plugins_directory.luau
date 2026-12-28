local fixtures = require("fixtures")
local t = require("heiko").test
local ui = require("ui")
local button = ui.only_hittable_button
local slot = "heiko.provider"

local function publish(app, entries, choices)
	local empty = json.decode("[]")
	app:host_update({Catalog = {
		agent = "coder",
		plugins = {
			{name = "workspace", description = "Workspace engine", ui = false},
			{name = "heiko-luau-plugins", description = "Luau plugins", ui = true},
		},
		slots = if choices then {{name = slot, candidates = choices}} else empty,
		plugin_data = {["heiko-luau-plugins"] = {plugins = entries, source = "heiko-plugins"}},
		owners = fixtures.owners({ {id = "personal", name = "Acme"} }),
		repos = { { id = "heiko-plugins", kind = "plugins", name = "heiko-plugins", path = "/fixture/plugins" } },
		store = {path = "", size = "", sample_query = ""},
		pull_requests = false,
		models = {options = empty, settings = {hidden = empty}, agents = empty,
			access = {label = "", signed_in = false}},
	}})
end

local function entry(name, kind, version)
	local state = if kind == "broken"
		then { kind = "broken", error = "Fixture error", rejected = "no_active_version" }
		elseif kind == "disabled" then { kind = "disabled", source = if name == "disabled-override" then "override" else "user" }
		else fixtures.active_package(name)
	return {
		name = name, description = name .. " summary", version = version or "1.0.0",
		state = state, tests = json.decode("[]"),
	}
end

local function open(app)
	app:open("client-plugins-directory")
	ui.assert_default_root(app, "Plugins")
end

t.screen("client_plugins_directory separates open, enablement and Write a plugin", function(app)
	for _, width in {390, 1440} do
		app:resize(width, 900)
		publish(app, {entry("alpha", "active"), entry("disabled-override", "disabled"), entry("broken-layout", "broken")})
		open(app)
		if width < 900 then
			app:assert_text("does not load")
			app:assert_text("Workspace engine")
		else
			app:assert_text("broken-layout")
			app:assert_text("workspace")
		end
		app:take_events()
		for _, element in app:elements() do
			assert(not (element.kind == "button" and (element.text == "workspace"
				or element.text == "Enable workspace" or element.text == "Disable workspace")))
		end
		app:click(button(app, "alpha"))
		t.equal(app:route(), 'Plugin { plugin: "heiko-luau-plugins", page: "luau-plugins", params: {"entry": "alpha"} }')
		for _, event in app:take_events() do assert(event.PluginAct == nil) end
		open(app)
		app:take_events()
		app:click(button(app, "Disable alpha"))
		t.equal(app:route(), "Plugins")
		local events = app:take_events()
		t.equal(#events, 1)
		t.equal(events[1].PluginAct.plugin, "heiko-luau-plugins")
		t.equal(events[1].PluginAct.action, {act = "set_enabled", plugin = "alpha", enabled = false})
		-- Wait for the host to confirm the package was disabled.
		button(app, "Disable alpha")

		publish(app, {entry("disabled-override", "disabled"), entry("broken-layout", "broken"), entry("alpha", "disabled")})
		button(app, "Enable disabled-override")
		app:take_events()
		app:click(button(app, "Enable alpha"))
		local restore = app:take_events()
		t.equal(#restore, 1)
		t.equal(restore[1].PluginAct.action, {act = "set_enabled", plugin = "alpha", enabled = true})
		-- The host might reject the save or the candidate could fail its tests.
		button(app, "Enable alpha")
		if width < 900 then
			app:assert_text("does not load")
		else
			app:assert_text("broken-layout")
		end
		app:take_events()
		app:click(button(app, "Write a plugin"))
		t.equal(app:route(), "NewRun")
		app:type("describe work")
		app:assert_text("/plugin ")
		app:assert_text("describe work")
		for _, event in app:take_events() do
			assert(event.NewRun == nil and event.Say == nil and event.PluginAct == nil)
		end
	end
end)

t.screen("client_plugins_directory keeps Roles separate across catalog reorder", function(app)
	for _, width in {390, 1440} do
		local target = if width == 390 then "heiko-openrouter" else "heiko-chatgpt"
		local other = if width == 390 then "heiko-chatgpt" else "heiko-openrouter"
		app:resize(width, 900)
		publish(app, {entry("disabled-override", "disabled")}, {"heiko-chatgpt", "heiko-openrouter"})
		open(app)
		app:take_events()
		app:click(button(app, target))
		local events = app:take_events()
		t.equal(#events, 1)
		t.equal(events[1].Ui.event, {plugin = "heiko.slots", key = slot, value = target})
		t.equal(type(events[1].Ui.class_a.stamp), "table")
		app:host_update({Ui = events[1].Ui.event})
		publish(app, {entry("disabled-override", "disabled")}, {target, other})
		t.equal(app:route(), "Plugins")
		button(app, "Enable disabled-override")
		button(app, target .. ", preferred")
		t.equal(#app:take_events(), 0)
	end
end)
