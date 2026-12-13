-- Ported Agents overview and links to existing chats (#360).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local SECRET_CANARY = "SECRET_AGENT_KEY_MUST_NOT_LEAK_360"
local empty = json.decode("[]")

local function agent_entry(name, purpose, status, chat, used_today, cap_today)
	return {
		name = name,
		purpose = purpose,
		status = status,
		triggers = {
			{
				name = "tick",
				kind = { kind = "schedule", every = "15m", days = empty },
				next = 1800000000,
			},
		},
		versions = empty,
		used_today = used_today,
		cap_today = cap_today,
		queued = 2,
		last = { at = 1700000000, line = "Checked " .. name },
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = {
			{ name = "GITHUB_TOKEN", set = true, value = SECRET_CANARY },
		},
		notices = empty,
		scheduled = empty,
	}
end

local function make_run(id, project)
	return {
		id = id,
		title = id,
		agent = "coder",
		model = "gpt-6-luna",
		project = project,
		status = "Running",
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
		cost_before = 0,
	}
end

local function publish(app, projects, agents)
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = projects,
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

local function find_row_button(app, agent_name, button_label, min_x)
	local elements = app:elements()
	local row_idx = nil
	for index, el in ipairs(elements) do
		if el.text == agent_name and (min_x == nil or el.x >= min_x) then
			row_idx = index
		end
	end
	if row_idx == nil then
		return nil
	end
	for index = row_idx + 1, #elements do
		local el = elements[index]
		if el.kind == "button" and el.text == button_label and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
end

local function seed_projects()
	return {
		{ id = "home", name = "Home", repos = empty, hidden = false },
		{
			id = "proj-triage-1",
			name = "triage-bot-alpha",
			repos = empty,
			hidden = false,
			plugins = { ["heiko-agents"] = { agent = "triage-bot-alpha" } },
		},
		{
			id = "proj-triage-2",
			name = "triage-bot-beta",
			repos = empty,
			hidden = false,
			plugins = { ["heiko-agents"] = { agent = "triage-bot-beta" } },
		},
		{
			id = "proj-triage-3",
			name = "triage-bot-pending",
			repos = empty,
			hidden = false,
			plugins = { ["heiko-agents"] = { agent = "triage-bot-pending" } },
		},
	}
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agents_overview " .. mode .. " opens second similar agent, handles missing chat, and preserves identity across reorder",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-inbox")
			app:open("agents")
			publish(app, seed_projects(), {
				agent_entry("triage-bot-alpha", "First similar bot", { state = "waiting" }, "run-triage-1", 200000, 1000000),
				agent_entry("triage-bot-beta", "Second similar bot", { state = "at_cap" }, "run-triage-2", 1000000, 1000000),
				agent_entry("triage-bot-pending", "Missing chat bot", { state = "waiting" }, nil, 0, 1000000),
			})
			app:host_update({ Run = make_run("run-triage-1", "proj-triage-1") })
			app:host_update({ Run = make_run("run-triage-2", "proj-triage-2") })
			app:take_events()

			require_client_root(app)
			app:assert_layout_clean()
			t.equal(has_text(app, "triage-bot-alpha", min_x), true)
			t.equal(has_text(app, "triage-bot-beta", min_x), true)
			t.equal(has_text(app, "No chat yet", min_x), true)
			t.equal(has_text(app, SECRET_CANARY, nil), false, "secret values must never appear")

			-- Allow more emits PluginAct for the exact second agent.
			local allow_btn = find_row_button(app, "triage-bot-beta", "Allow as much again today", min_x)
			assert(allow_btn ~= nil, "expected Allow as much again today button")
			app:assert_hittable(allow_btn.id)
			app:click(allow_btn.id)
			local allow_events = app:take_events()
			t.equal(#allow_events, 1)
			t.equal(allow_events[1].PluginAct.plugin, "heiko-agents")
			t.equal(allow_events[1].PluginAct.action, { act = "allow_more", agent = "triage-bot-beta" })

			-- Open chat for the 2nd similarly named agent -> navigates to its exact run.
			local open_btn = find_row_button(app, "triage-bot-beta", "Open chat", min_x)
			assert(open_btn ~= nil, "expected Open chat button for triage-bot-beta")
			app:assert_hittable(open_btn.id)
			app:click(open_btn.id)
			app:assert_route('Run(RunId("run-triage-2"))')

			-- Return to Agents overview, reorder catalog, and open project entry.
			app:open("agents")
			publish(app, seed_projects(), {
				agent_entry("triage-bot-beta", "Second similar bot", { state = "waiting" }, "run-triage-2", 250000, 1000000),
				agent_entry("triage-bot-alpha", "First similar bot", { state = "waiting" }, "run-triage-1", 200000, 1000000),
			})
			app:take_events()
			app:assert_layout_clean()

			local proj_btn = find_row_button(app, "triage-bot-beta", "Project", min_x)
			assert(proj_btn ~= nil, "expected Project button for triage-bot-beta")
			app:assert_hittable(proj_btn.id)
			app:click(proj_btn.id)
			app:assert_route("Inbox { done: false, item: None }")
		end
	)
end

t.screen("client_agents_overview renders empty state and omits removed agent without leaking keys", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("agents")
	publish(app, { { id = "home", name = "Home", repos = empty, hidden = false } }, empty)
	app:take_events()

	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "No agents yet.", 244), true)
	t.equal(has_text(app, SECRET_CANARY, nil), false)
end)
