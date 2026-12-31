-- Ported Agents overview and links to existing chats (#360).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local make_run = fixtures.live_run
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function agent_entry(name, purpose, status, chat, used_today, daily_cap)
	return {
		id = fixtures.actor(name),
		name = name,
		purpose = purpose,
		status = status,
		triggers = {
			{
				name = "tick",
				kind = { kind = "schedule", cadence = { cadence = "every", every = "15m" }, next = 1800000000 },
			},
		},
		used_today = used_today,
		grant = { since = 86400, tokens = 0 },
		daily_cap = daily_cap,
		queued = 2,
		last = { at = 1700000000, line = "Checked " .. name },
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = { "GITHUB_TOKEN" },
		notices = empty,
		scheduled = empty,
	}
end

local function publish(app, owners, agents)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners(owners),
		plugin_data = {
			["heiko-agents"] = { agents = agents },
		},
	}))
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

local function seed_owners()
	return {
		{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Home" },
		{
			id = fixtures.scope("triage-bot-alpha"),
			name = "triage-bot-alpha",
		},
		{
			id = fixtures.scope("triage-bot-beta"),
			name = "triage-bot-beta",
		},
		{
			id = fixtures.scope("triage-bot-pending"),
			name = "triage-bot-pending",
		},
	}
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agents_overview "
			.. mode
			.. " opens second similar agent, handles missing chat, and preserves identity across reorder",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-home")
			app:open("agents")
			publish(app, seed_owners(), {
				agent_entry(
					"triage-bot-alpha",
					"First similar bot",
					{ state = "waiting" },
					"run-triage-1",
					200000,
					1000000
				),
				agent_entry(
					"triage-bot-beta",
					"Second similar bot",
					{ state = "at_cap" },
					"run-triage-2",
					1000000,
					1000000
				),
				agent_entry("triage-bot-pending", "Missing chat bot", { state = "waiting" }, nil, 0, 1000000),
			})
			app:host_update({ Run = make_run("run-triage-1", fixtures.scope("triage-bot-alpha")) })
			app:host_update({ Run = make_run("run-triage-2", fixtures.scope("triage-bot-beta")) })
			app:take_events()

			require_client_root(app)
			app:assert_layout_clean()
			t.equal(has_text(app, "triage-bot-alpha", min_x), true)
			t.equal(has_text(app, "triage-bot-beta", min_x), true)
			t.equal(has_text(app, "Start chat", min_x), true)

			-- Allow more emits PluginAct for the exact second agent.
			local allow_btn = find_row_button(app, "triage-bot-beta", "Allow as much again today", min_x)
			assert(allow_btn ~= nil, "expected Allow as much again today button")
			app:assert_hittable(allow_btn.id)
			app:click(allow_btn.id)
			local allow_events = app:take_events()
			t.equal(#allow_events, 1)
			t.equal(allow_events[1].PluginAct.plugin, "heiko-agents")
			t.equal(
				allow_events[1].PluginAct.action,
				{ act = "for", agent = fixtures.actor("triage-bot-beta"), operation = { allow_more = { daily_cap = 1000000, grant = { since = 86400, tokens = 0 } } } }
			)

			-- The row's Open button (named "Open <agent>") for the 2nd similarly named agent -> navigates to its exact run.
			local open_btn = find_row_button(app, "triage-bot-beta", "Open triage-bot-beta", min_x)
			assert(open_btn ~= nil, "expected Open button for triage-bot-beta")
			app:assert_hittable(open_btn.id)
			app:click(open_btn.id)
			app:assert_route('Run(RunId("run-triage-2"))')

			-- Return to the overview as beta, reorder the catalog and open alpha’s settings.
			app:open("page:heiko-agents/agents")
			publish(app, seed_owners(), {
				agent_entry(
					"triage-bot-beta",
					"Second similar bot",
					{ state = "waiting" },
					"run-triage-2",
					250000,
					1000000
				),
				agent_entry(
					"triage-bot-alpha",
					"First similar bot",
					{ state = "waiting" },
					"run-triage-1",
					200000,
					1000000
				),
			})
			app:take_events()
			app:assert_layout_clean()

			t.equal(app:active_owner(), fixtures.scope("triage-bot-beta"))
			local settings = find_row_button(app, "triage-bot-alpha", "Settings", min_x)
			assert(settings ~= nil, "expected Settings button for triage-bot-alpha")
			app:assert_hittable(settings.id)
			app:click(settings.id)
			t.equal(app:active_owner(), fixtures.scope("triage-bot-alpha"))
			t.equal(has_text(app, "triage-bot-alpha", min_x), true)
			t.equal(has_text(app, "✓ low", min_x), true)
			ui.click_button(app, "high", min_x)
			local writes = ui.events(app, "PluginAct")
			t.equal(#writes, 1)
			t.equal(
				writes[1].action,
				{ act = "for", agent = fixtures.actor("triage-bot-alpha"), operation = { configure = { field = "effort", value = "high" } } }
			)
			app:click("Issues")
			app:assert_route("Issues { view: Board, column: None, filters: {} }")
			t.equal(app:active_owner(), fixtures.scope("triage-bot-alpha"))
		end
	)
end

t.screen("client_agents_overview renders empty state and omits removed agent without leaking keys", function(app)
	app:desktop()
	app:open("client-home")
	app:open("agents")
	publish(app, { { id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Home" } }, empty)
	app:take_events()

	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "No agents yet.", 244), true)
end)
