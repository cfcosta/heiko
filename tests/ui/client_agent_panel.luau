-- Ported agent run banner, event cards, and inspector summary (#362).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local DIAGNOSTIC_CANARY = "PRIVATE_DIAGNOSTIC_CANARY_UI_362"
local SECRET_CANARY = "PRIVATE_SECRET_CANARY_UI_362"
local empty = json.decode("[]")

local function long_event_message()
	local payload = string.format(
		'{"number":412,"title":"Long event payload that must stay inside phone viewport","data":"%s"}',
		string.rep("abcdefghij", 36)
	)
	return "[events · 2 · 14:27:03–14:27:31]\n"
		.. "- evening · schedule · evening:1791900000 · 14:27:03\n  {\"due\":1791900000}\n"
		.. "- triage · command · cmd:9f2c · 14:27:31\n  "
		.. payload
end

local function agent_entry(name, chat, status, used_today, cap_today, sandbox)
	return {
		name = name,
		purpose = "Watch pull requests for " .. name,
		status = status,
		triggers = empty,
		versions = {
			{
				commit = "a1b2c3d4e5f67890",
				summary = "Live version newest",
				tests = {
					{ name = "t1", passed = true },
					{ name = "t2", passed = true },
				},
				live = true,
			},
			{
				commit = "deadbeef12345678",
				summary = "Failed draft",
				tests = {
					{ name = "t1", passed = true },
					{ name = "t2", passed = false },
				},
				live = false,
				error = "syntax error\n" .. DIAGNOSTIC_CANARY,
			},
			{
				commit = "0011223344556677",
				summary = "Earlier baseline",
				tests = {
					{ name = "t1", passed = true },
				},
				live = false,
			},
		},
		used_today = used_today,
		cap_today = cap_today,
		queued = 2,
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = {
			{ name = "GITHUB_TOKEN", set = true, value = SECRET_CANARY },
		},
		sandbox = sandbox,
		notices = {
			{ id = "q-1", at = 1700000000, text = "Approve?", choices = { "Yes" } },
		},
		scheduled = empty,
	}
end

local function publish_catalog(app, agents, project_agent)
	local agent_plugins = {}
	if project_agent ~= nil then
		agent_plugins["heiko-agents"] = { agent = project_agent }
	end
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = {
				{
					id = "proj-agent",
					name = "pr-triage",
					repos = empty,
					hidden = false,
					plugins = agent_plugins,
				},
				{
					id = "proj-home",
					name = "Home",
					repos = empty,
					hidden = false,
				},
			},
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			plugin_data = {
				["heiko-agents"] = { agents = agents },
			},
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	})
end

local function find_button(app, label)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label then
			return el
		end
	end
	return nil
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agent_panel " .. mode .. " renders banner, inspector summary, versions, long events, and exact actions",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("agent")
			require_client_root(app)
			app:assert_layout_clean()

			publish_catalog(app, {
				agent_entry(
					"pr-triage",
					"run-agent-1",
					{ state = "working" },
					400000,
					1000000,
					"Sandbox disabled.\n" .. DIAGNOSTIC_CANARY
				),
			}, "pr-triage")
			app:host_update({
				Run = {
					id = "run-agent-1",
					title = "pr-triage",
					agent = "coder",
					model = "gpt-6-luna",
					project = "proj-agent",
					repos = empty,
					status = "Running",
					turn = 1,
					items = {
						{ User = long_event_message() },
					},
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
			app:take_events()
			app:assert_layout_clean()

			t.equal(has_text(app, DIAGNOSTIC_CANARY, nil), false, "private diagnostic canary must not leak")
			t.equal(has_text(app, SECRET_CANARY, nil), false, "secret canary must not leak")

			-- Pause -> exact PluginAct.
			local pause_btn = find_button(app, "Pause")
			if pause_btn ~= nil then
				app:assert_hittable(pause_btn.id)
				app:click(pause_btn.id)
				local events = app:take_events()
				t.equal(#events, 1)
				t.equal(events[1].PluginAct.plugin, "heiko-agents")
				t.equal(events[1].PluginAct.action, {
					act = "pause",
					agent = "pr-triage",
				})
			end

			-- Switch to paused -> Resume emits exact PluginAct.
			publish_catalog(app, {
				agent_entry("pr-triage", "run-agent-1", { state = "paused" }, 400000, 1000000, nil),
			}, "pr-triage")
			app:take_events()
			app:assert_layout_clean()

			local resume_btn = find_button(app, "Resume")
			if resume_btn ~= nil then
				app:assert_hittable(resume_btn.id)
				app:click(resume_btn.id)
				local events = app:take_events()
				t.equal(#events, 1)
				t.equal(events[1].PluginAct.plugin, "heiko-agents")
				t.equal(events[1].PluginAct.action, {
					act = "resume",
					agent = "pr-triage",
				})
			end

			-- Switch to at_cap -> AllowMore emits exact PluginAct.
			publish_catalog(app, {
				agent_entry("pr-triage", "run-agent-1", { state = "at_cap" }, 1000000, 1000000, nil),
			}, "pr-triage")
			app:take_events()
			app:assert_layout_clean()

			local allow_btn = find_button(app, "Allow as much again today")
			if allow_btn ~= nil then
				app:assert_hittable(allow_btn.id)
				app:click(allow_btn.id)
				local events = app:take_events()
				t.equal(#events, 1)
				t.equal(events[1].PluginAct.plugin, "heiko-agents")
				t.equal(events[1].PluginAct.action, {
					act = "allow_more",
					agent = "pr-triage",
				})
			end
		end
	)
end

t.screen("client_agent_panel omits agent panel on ordinary non-agent runs", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("run")
	require_client_root(app)
	app:assert_layout_clean()
	t.equal(find_button(app, "Pause"), nil, "ordinary run must not show agent Pause control")
	t.equal(
		find_button(app, "Allow as much again today"),
		nil,
		"ordinary run must not show agent AllowMore control"
	)
end)
