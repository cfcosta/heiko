local t = require("heiko").test

local function owner(app)
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
	t.equal(root.body_adapter, false)
end

local function fetch(app, project)
	app:assert_text("Drawing…")
	local events = app:events()
	t.equal(app:events(), events)
	t.equal(app:take_events(), events)
	t.equal(#app:take_events(), 0)
	t.equal(#events, 1)
	local request = assert(events[1].PluginFetch)
	t.equal(request.plugin, "heiko-luau-plugins")
	t.equal(request.action.act, "settings_view")
	t.equal(request.action.plugin, "heiko-compaction")
	t.equal(request.action.fields, "luau-settings/heiko-compaction/" .. (project or "") .. "/")
	assert(request.key:find("heiko-settings-child/", 1, true) == 1)
	return request
end

local function reply(app, request, key, label)
	app:host_update({PluginFetched = {
		plugin = request.plugin, key = key,
		reply = {tree = {
			piece = "switch", label = label, on = true, action = "setting/set",
			args = {key = "idle", value = false},
		}},
	}})
end

local function assert_absent(app, label)
	for _, element in app:elements() do
		assert(element.text ~= label, "unexpected " .. label)
	end
end

local function save(app, label, project)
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
	if project then t.equal(request.project, project) else assert(request.project == nil or request.project == json.decode("null")) end
	t.equal(request.settings.plugins["heiko-compaction"].idle, false)
end

t.screen("client_settings_slots correlates compaction settings and preserves the exact Back route", function(app)
	if app:root().platform == "phone" then
		app:resize(390, 844)
		app:open("client-settings-project")
		owner(app)
		app:assert_text("Waiting for the page from your computer.")
		app:take_events()
		local layout = {compact = true, width = 10}
		local page = {view = "page", plugin = "heiko-luau-plugins", page = "luau-plugins",
			params = {entry = "heiko-compaction", scope = "heiko-agent"}}
		local title = {view = "title", plugin = page.plugin, page = page.page, params = page.params}
		app:host_update({Views = {answers = {
			{{view = page, layout = layout}, {built = "page", framed = true, tree = {piece = "text", text = "Paired settings body"}}},
			{{view = title, layout = layout}, {built = "title", title = "Paired settings title"}},
		}}})
		app:assert_text("Paired settings title")
		app:assert_text("Paired settings body")
		assert_absent(app, "Waiting for the page from your computer.")
		return
	end

	for _, width in {390, 1440} do
		app:resize(width, 900)
		app:open("history")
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

		app:open("client-settings-project")
		owner(app)
		assert(app:route():find('"scope": "heiko-agent"', 1, true))
		local project = fetch(app, "heiko-agent")
		assert(project.key ~= global.key)
		reply(app, global, global.key, "Late global result")
		assert_absent(app, "Late global result")
		app:assert_text("Drawing…")
		reply(app, project, project.key, "Project idle compaction")
		assert_absent(app, "Drawing…")
		save(app, "Project idle compaction", "heiko-agent")
		app:open("client-settings-back")
		t.equal(app:route(), global_route)
		assert_absent(app, "Project idle compaction")
		local revisited = fetch(app, nil)
		assert(revisited.key ~= global.key)
		app:open("client-settings-back")
		t.equal(app:route(), "History")
		reply(app, revisited, revisited.key, "Late reply after Back")
		assert_absent(app, "Late reply after Back")
	end
end)

t.screen("client_settings_slots distinguishes an unavailable provider from a pending settings fetch", function(app)
	app:resize(390, 844)
	app:open("client-settings-unavailable")
	owner(app)
	if app:root().platform == "phone" then
		app:assert_text("Waiting for the page from your computer.")
		app:take_events()
		local key = {layout = {compact = true, width = 10},
			view = {view = "page", plugin = "missing-settings-provider", page = "settings", params = {}}}
		app:host_update({Views = {answers = {{key, {built = "nothing"}}}}})
		app:assert_text("This page is unavailable on the phone.")
	else
		app:assert_text("Plugin 'missing-settings-provider' is not installed.")
	end
	assert_absent(app, "Drawing…")
	t.equal(#app:take_events(), 0)
end)
