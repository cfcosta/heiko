-- Ported agent run banner, event cards, and inspector summary (#362).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local find_button = ui.find_button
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
		.. '- evening · schedule · evening:1791900000 · 14:27:03\n  {"due":1791900000}\n'
		.. "- triage · command · cmd:9f2c · 14:27:31\n  "
		.. payload
end

local function agent_entry(name, chat, status, used_today, daily_cap, sandbox)
	return {
		id = fixtures.actor(name),
		name = name,
		purpose = "Watch pull requests for " .. name,
		status = status,
		triggers = empty,
		versions = {
			{
				commit = "a1b2c3d4e5f67890",
				summary = "Live version newest",
				tests = {
					{ file = "agent", name = "t1", passed = true },
					{ file = "agent", name = "t2", passed = true },
				},
				live = true,
			},
			{
				commit = "deadbeef12345678",
				summary = "Failed draft",
				tests = {
					{ file = "agent", name = "t1", passed = true },
					{ file = "agent", name = "t2", passed = false },
				},
				live = false,
				error = "syntax error\n" .. DIAGNOSTIC_CANARY,
			},
			{
				commit = "0011223344556677",
				summary = "Earlier baseline",
				tests = {
					{ file = "agent", name = "t1", passed = true },
				},
				live = false,
			},
		},
		used_today = used_today,
		grant = { since = 86400, tokens = 0 },
		daily_cap = daily_cap,
		queued = 2,
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = {
			{ name = "GITHUB_TOKEN", set = true, value = SECRET_CANARY },
		},
		sandbox = sandbox,
		notices = {
			{
				id = "0199b283-f06a-722b-8c75-476700ee0009",
				kind = "choices",
				at = 1700000000,
				text = "Approve?",
				choices = { "Yes" },
			},
		},
		scheduled = empty,
	}
end

local function publish_catalog(app, agents)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners({
			{
				id = fixtures.scope("pr-triage"),
				name = "pr-triage",
			},
			{
				id = "personal",
				name = "Home",
			},
		}),
		plugin_data = {
			["heiko-agents"] = { agents = agents },
		},
	}))
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agent_panel " .. mode .. " renders banner, inspector summary, versions, long events, and exact actions",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("agents")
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
			})
			app:host_update({
				Run = fixtures.run({
					id = "run-agent-1",
					title = "pr-triage",
					model = "gpt-6-luna",
					project = fixtures.scope("pr-triage"),
					status = "Running",
					items = {
						{ User = long_event_message() },
						{
							Events = {
								span = "14:27:03",
								omitted = 0,
								events = {
									{
										kind = "schedule",
										trigger = "weekly",
										id = "actual-delivery-7",
										time = "14:27:03",
										data_preview = string.rep("preview ", 23),
									},
								},
							},
						},
					},
				}),
			})
			app:click(assert(find_button(app, "Open pr-triage"), "missing Open").id)
			app:assert_route('Run(RunId("run-agent-1"))')
			t.equal(has_text(app, "2 events", nil), false, "user text cannot create a delivery card")
			t.equal(has_text(app, "actual-delivery-7", nil), true, "missing the real card")
			app:take_events()
			app:assert_layout_clean()

			t.equal(has_text(app, DIAGNOSTIC_CANARY, nil), false, "private diagnostic canary must not leak")
			t.equal(has_text(app, SECRET_CANARY, nil), false, "secret canary must not leak")

			local function expect_action(label, act, expected)
				local button = assert(find_button(app, label), "missing " .. label)
				app:scroll_into_view(button.id)
				app:assert_hittable(button.id)
				app:click(button.id)
				local events = app:take_events()
				t.equal(#events, 1)
				t.equal(events[1].PluginAct.plugin, "heiko-agents")
				t.equal(
					events[1].PluginAct.action,
					{ act = act, agent = fixtures.actor("pr-triage"), expected = expected }
				)
			end

			local function update(status, used)
				publish_catalog(app, {
					agent_entry("pr-triage", "run-agent-1", status, used, 1000000, nil),
				})
				app:take_events()
				app:assert_layout_clean()
			end

			expect_action("Pause", "pause")
			update({ state = "paused" }, 400000)
			expect_action("Resume", "resume")
			update({ state = "broken", paused = true, error = "Meter unavailable" }, 400000)
			t.equal(find_button(app, "Pause"), nil)
			t.equal(has_text(app, "broken", nil), true)
			expect_action("Resume", "resume")
			update({ state = "broken", paused = false, error = "Meter unavailable" }, 400000)
			expect_action("Pause", "pause")
			update({ state = "at_cap" }, 1000000)
			if mode == "phone" then
				app:click(assert(find_button(app, "2 for you"), "missing details").id)
				app:take_events()
			end
			app:assert_layout_clean()
			t.equal(has_text(app, "Live version newest", nil), true)
			t.equal(has_text(app, DIAGNOSTIC_CANARY, nil), false)
			t.equal(has_text(app, SECRET_CANARY, nil), false)
			expect_action(
				"Allow as much again today",
				"allow_more",
				{ daily_cap = 1000000, grant = { since = 86400, tokens = 0 } }
			)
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
	t.equal(find_button(app, "Allow as much again today"), nil, "ordinary run must not show agent AllowMore control")
end)
