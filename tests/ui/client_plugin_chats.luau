-- Plugin workspace links, scope switching, chats, and Write a plugin (#372).
local t = require("heiko").test
local empty = json.decode("[]")

local function publish(app, own_project, with_manager)
	local plugins = empty
	if with_manager then
		plugins = {
			{ name = "heiko-luau-plugins", description = "Luau plugins", ui = true },
		}
	end
	app:host_update({
		Catalog = {
			agent = "coder",
			agent_source = "/home/alice/.config/heiko/agent-secret-cfg.toml",
			plugins = plugins,
			slots = empty,
			projects = {
				{ id = "acme-app", name = "Acme", repos = empty },
				{ id = "acme-api", name = "Acme API", repos = empty },
				{ id = "plugins-ws", name = "Plugins", repos = empty },
			},
			plugin_data = {
				["heiko-luau-plugins"] = {
					own_project = own_project,
					plugins = {
						{
							name = "todo-helper",
							description = "Tracks todos",
							version = "1.0.0",
							standing = { state = "active" },
							keeps_earlier = false,
							tests = {
								{ file = "tests/todo.luau", name = "adds item", passed = true },
							},
						},
					},
				},
			},
			repos = {
				{
					id = "heiko-plugins",
					project = "plugins-ws",
					name = "heiko-plugins",
					path = "/home/alice/secret/heiko-plugins",
				},
			},
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	})
end

local function publish_run(app, id, project, title)
	app:host_update({
		Run = {
			id = id,
			title = title,
			agent = "coder",
			model = "gpt-6.2-sol",
			project = project,
			repos = empty,
			status = "Interrupted",
			turn = 1,
			items = empty,
			plan = empty,
			limits = { elapsed = { secs = 0, nanos = 0 } },
			usage = { tokens = 0, cost = 0, plugin_cost = 0 },
			context = { used = 0 },
			plugins = empty,
			children = empty,
			origin = "Root",
			started = "just now",
			log = empty,
			cost_before = 0.0,
		},
	})
end

local function button(app, label, min_x)
	local matches = {}
	for _, element in app:elements() do
		if element.kind == "button" and element.text == label and (min_x == nil or element.x >= min_x) and pcall(function()
			app:assert_hittable(element.id)
		end) then
			table.insert(matches, element.id)
		end
	end
	t.equal(#matches, 1, label)
	return matches[1]
end

local function visible_text(app)
	local lines = {}
	for _, element in app:elements() do
		if element.text and element.text ~= "" then
			table.insert(lines, element.text)
		end
	end
	return table.concat(lines, "\n")
end

t.screen(
	"client_plugin_chats_opens_scope_returns_opens_chat_and_writes_plugin",
	function(app)
		for _, size in { { 1440, 900 }, { 390, 844 } } do
			app:resize(size[1], size[2])
			app:open("client-inbox")
			app:open("plugins-yours")
			publish(app, "plugins-ws", true)
			publish_run(app, "plugin-chat-1", "plugins-ws", "Build todo plugin")
			publish_run(app, "other-run-1", "acme-app", "Unrelated app run")
			app:assert_layout_clean()
			app:assert_text("Build todo plugin")

			-- Open package detail, verify Applies to scopes omit own_project.
			app:click(button(app, "Open todo-helper 1.0.0"))
			app:assert_layout_clean()
			app:assert_text("Applies to")
			app:assert_text("Everywhere")
			app:assert_text("Acme")
			app:assert_text("Acme API")

			local detail_text = visible_text(app)
			assert(
				string.find(detail_text, "/home/alice/secret/heiko-plugins", 1, true) == nil,
				"private workspace path leaked"
			)
			assert(
				string.find(detail_text, "agent-secret-cfg.toml", 1, true) == nil,
				"private agent config leaked"
			)

			app:click(button(app, "Acme API", size[1] >= 720 and 244 or nil))
			app:assert_layout_clean()

			app:click(button(app, "Your plugins"))
			app:assert_layout_clean()

			-- Open existing plugin chat.
			app:click(button(app, "Open Build todo plugin"))
			app:assert_layout_clean()

			-- Return and start writing a plugin (no auto-publish / auto-launch).
			app:open("plugins-yours")
			publish(app, "plugins-ws", true)
			publish_run(app, "plugin-chat-1", "plugins-ws", "Build todo plugin")
			publish_run(app, "other-run-1", "acme-app", "Unrelated app run")
			app:assert_layout_clean()
			app:take_events()
			app:click(button(app, "Write a plugin"))
			app:assert_layout_clean()

			local events = app:take_events()
			for _, ev in ipairs(events) do
				assert(ev.NewRun == nil, "Write a plugin must not auto-launch a run")
				assert(ev.PluginAct == nil, "Write a plugin must not auto-publish")
			end
		end
	end
)

t.screen(
	"client_plugin_chats_hides_write_when_workspace_removed_or_access_revoked",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("plugins-yours")
		publish(app, nil, true)
		app:assert_layout_clean()
		app:assert_text("The plugins repository is not listed yet.")

		publish(app, "plugins-ws", false)
		app:assert_layout_clean()
		app:assert_text("Plugin writing is unavailable.")
	end
)
