local t = require("heiko").test
local ui = require("ui")
local owner = ui.assert_default_root

local function fetch(app, owner)
	app:assert_text("Drawing…")
	local events = app:events()
	t.equal(app:events(), events)
	t.equal(app:take_events(), events)
	t.equal(#app:take_events(), 0)
	t.equal(#events, 1)
	local request = assert(events[1].PluginFetch)
	t.equal(request.plugin, "heiko-luau-plugins")
	t.equal(request.query.view, "settings")
	t.equal(request.query.plugin, "heiko-compaction")
	t.equal(request.query.fields, "luau-settings/heiko-compaction/" .. (owner or "") .. "/")
	assert(
		request.key:find("heiko-plugin-details-settings/", 1, true) == 1
			or request.key:find("heiko-settings-child/", 1, true) == 1,
		"unexpected settings fetch key: " .. tostring(request.key)
	)
	return request
end

local function reply(app, request, key, label)
	app:host_update({PluginFetched = {
		plugin = request.plugin, key = key,
		reply = {Ok = {
			tree = "plan",
			root = {piece = "button", key = "idle", label = label, binding = 1},
			bindings = {["1"] = {
				act = "plugin", action = "setting/set", args = {key = "idle", value = false},
			}},
		}},
	}})
end

local function assert_absent(app, label)
	assert(not ui.has_text(app, label), "unexpected " .. label)
end

local function save(app, label, owner)
	app:open("client-settings-bottom")
	app:assert_visible(label)
	app:assert_hittable(label)
	app:click(label)
	local writes = {}
	for _, event in app:take_events() do
		if event.PluginSettings then
			table.insert(writes, event.PluginSettings)
		else
			local clear = assert(event.Ui, "unexpected settings action")
			t.equal(clear.event.plugin, "heiko-luau-plugins")
			t.equal(clear.event.key, "rejected/heiko-compaction")
		end
	end
	t.equal(#writes, 1)
	local request = writes[1]
	t.equal(request.plugin, "heiko-luau-plugins")
	local edit = request.edit
	local settings = edit.defaults
	if owner then
		t.equal(edit.override.owner, owner)
		t.equal(settings, nil)
		settings = edit.override.value
	end
	t.equal(settings.plugins["heiko-compaction"].idle, false)
end

for _, mode in {"desktop", "phone"} do
	t.screen(mode .. " client_settings_slots correlates compaction settings and preserves the exact Back route", function(app)
		app[mode](app)
		for _, width in {390, 1440} do
			app:resize(width, 900)
			app:open("conversations")
			app:take_events()
			app:open("client-settings-compaction")
			owner(app)
			local global_route = app:route()
			local global = fetch(app, nil)
			reply(app, global, global.key .. "-wrong", "Wrong settings reply")
			assert_absent(app, "Wrong settings reply")
			app:assert_text("Drawing…")
			reply(app, global, global.key, "Global idle compaction")
			assert_absent(app, "Drawing…")
			save(app, "Global idle compaction", nil)

			app:open("client-settings-owner")
			owner(app)
			assert(app:route():find('"scope": "agent-0199b283-f06a-722b-8c75-476700ee1000"', 1, true))
			local owner = fetch(app, "agent-0199b283-f06a-722b-8c75-476700ee1000")
			assert(owner.key ~= global.key)
			reply(app, global, global.key, "Late global result")
			assert_absent(app, "Late global result")
			app:assert_text("Drawing…")
			reply(app, owner, owner.key, "Workspace idle compaction")
			assert_absent(app, "Drawing…")
			save(app, "Workspace idle compaction", "agent-0199b283-f06a-722b-8c75-476700ee1000")
			app:open("client-settings-back")
			t.equal(app:route(), global_route)
			assert_absent(app, "Workspace idle compaction")
			local revisited = fetch(app, nil)
			assert(revisited.key ~= global.key)
			app:open("client-settings-back")
			t.equal(app:route(), "Conversations")
			reply(app, revisited, revisited.key, "Late reply after Back")
			assert_absent(app, "Late reply after Back")
		end
	end)

	t.screen(mode .. " client_settings_slots distinguishes an unavailable provider from a pending settings fetch", function(app)
		app[mode](app)
		app:resize(390, 844)
		app:open("client-settings-unavailable")
		owner(app)
		app:assert_text("Plugin 'missing-settings-provider' is not installed.")
		assert_absent(app, "Drawing…")
		t.equal(#app:take_events(), 0)
	end)
end
