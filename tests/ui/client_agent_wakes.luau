-- Ported agent wake schedules and cancel selected scheduled item (#363).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local make_run = fixtures.live_run
local find_button = ui.find_button
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function seed_owners()
	return {
		{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Home" },
		{
			id = fixtures.scope("alpha"),
			name = "alpha",
		},
		{
			id = fixtures.scope("beta"),
			name = "beta",
		},
	}
end

local function trigger_entry(name, source, every, action, problem)
	return {
		name = name,
		kind = {
			kind = "poll",
			action = action or "wake",
			error = problem,
			source = source,
			every = every,
			next = 1700000300,
		},
		last = 1700000000,
	}
end

local function scheduled_entry(name, note, next_sec, repeating, id)
	local when = if repeating
		then { kind = "repeat", cadence = "daily_at", at = "09:00", days = { "Mon", "Fri" } }
		else { kind = "once" }
	return {
		name = name,
		id = id or "0199b283-f06a-722b-8c75-476700ee0810",
		note = note,
		when = when,
		action = "wake",
		next = next_sec,
	}
end

local function agent_entry(name, chat, triggers, scheduled)
	return {
		id = fixtures.actor(name),
		name = name,
		purpose = "Agent " .. name,
		status = { state = "waiting" },
		triggers = triggers,
		used_today = 0,
		grant = { since = 86400, tokens = 0 },
		daily_cap = 1000000,
		queued = 0,
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = { "API_KEY" },
		notices = empty,
		scheduled = scheduled,
	}
end

local function publish(app, agents)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners(seed_owners()),
		plugin_data = {
			["heiko-agents"] = { agents = agents },
		},
	}))
end

local function find_row_button(app, row_text, button_label, min_x)
	local elements = app:elements()
	local row_idx = nil
	for index, el in ipairs(elements) do
		if el.text == row_text and (min_x == nil or el.x >= min_x) then
			row_idx = index
			break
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

local function open_timers(app, mode, min_x)
	app:host_update({ Run = make_run("run-beta", fixtures.scope("beta")) })
	app:take_events()

	require_client_root(app)
	app:assert_layout_clean()

	-- Open beta's agent conversation -> inspector preview shows beta's wakes.
	local open_beta = find_row_button(app, "beta", "Open beta", min_x)
	assert(open_beta ~= nil, "expected Open button for beta")
	app:click(open_beta.id)
	app:assert_route('Run(RunId("run-beta"))')
	app:take_events()

	-- On phone, open run details sheet if "See all" is inside inspector drawer.
	local see_all = find_button(app, "See all", nil)
	if see_all == nil and mode == "phone" then
		local details_btn = find_button(app, "Details", nil)
		if details_btn ~= nil then
			app:click(details_btn.id)
		end
		see_all = find_button(app, "See all", nil)
	end
	assert(see_all ~= nil, "expected See all button in inspector preview")
	app:assert_hittable(see_all.id)
	app:click(see_all.id)
	app:take_events()

	require_client_root(app)
	app:assert_layout_clean()
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agent_wakes "
			.. mode
			.. " navigates preview to full list, cancels second agent schedule, refreshes, and goes Back",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-home")
			app:open("agents")
			publish(app, {
				agent_entry("alpha", "run-alpha", { trigger_entry("alpha-poll", "alpha-only", "10m") }, {
					scheduled_entry(
						"daily-digest",
						"Alpha digest",
						1700000500,
						true,
						"0199b283-f06a-722b-8c75-476700ee0809"
					),
				}),
				agent_entry(
					"beta",
					"run-beta",
					{ trigger_entry("pr-poll", "GitHub PR acme/widgets#42", "5m", "notify", "Check GitHub access.") },
					{ scheduled_entry("daily-digest", "Beta digest", 1700000600, true) }
				),
			})
			app:host_update({ Run = make_run("run-alpha", fixtures.scope("alpha")) })
			open_timers(app, mode, min_x)
			t.equal(has_text(app, "beta / Triggers and timers", min_x), true)
			t.equal(has_text(app, "Inbox notice", min_x), true)
			t.equal(ui.has_text_substr(app, "Next check · ", min_x), true)
			t.equal(has_text(app, "Check GitHub access.", min_x), true)
			t.equal(ui.has_text_substr(app, "alpha-only", min_x), false)
			t.equal(has_text(app, "daily-digest", min_x), true)

			-- Request cancel on beta's "daily-digest" -> shows Confirm cancel & Keep, emits 0 events.
			local cancel_btn = find_row_button(app, "daily-digest", "Cancel", min_x)
			assert(cancel_btn ~= nil, "expected Cancel button for beta's daily-digest")
			app:assert_hittable(cancel_btn.id)
			app:click(cancel_btn.id)
			t.equal(#app:take_events(), 0)

			-- Confirm cancel -> emits exact PluginAct for ("beta", "daily-digest") and shows Cancelling...
			local confirm_btn = find_button(app, "Confirm cancel", min_x)
			assert(confirm_btn ~= nil, "expected Confirm cancel button")
			app:assert_hittable(confirm_btn.id)
			app:click(confirm_btn.id)
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1].PluginAct.plugin, "heiko-agents")
			t.equal(events[1].PluginAct.action, { act = "for", agent = fixtures.actor("beta"), operation = { unschedule = "0199b283-f06a-722b-8c75-476700ee0810" } })
			local req_id = events[1].PluginAct.request
			assert(type(req_id) == "string" and #req_id > 0, "expected request id")
			t.equal(has_text(app, "Cancelling...", min_x), true)

			-- Complete and refresh catalog -> beta's schedule removed, alpha's untouched.
			app:host_update({
				PluginActionFinished = {
					plugin = "heiko-agents",
					request = req_id,
				},
			})
			publish(app, {
				agent_entry("alpha", "run-alpha", { trigger_entry("alpha-poll", "github", "10m") }, {
					scheduled_entry(
						"daily-digest",
						"Alpha digest",
						1700000500,
						true,
						"0199b283-f06a-722b-8c75-476700ee0809"
					),
				}),
				agent_entry("beta", "run-beta", { trigger_entry("pr-poll", "github-prs", "5m") }, empty),
			})
			app:assert_layout_clean()
			t.equal(has_text(app, "daily-digest", min_x), false)
			t.equal(has_text(app, "Wakes agent", min_x), true)
			t.equal(has_text(app, "Check GitHub access.", min_x), false)

			-- Back returns to beta's run with 0 host events.
			local back_btn = find_button(app, "Back", min_x)
			assert(back_btn ~= nil, "expected Back button on full wakes page")
			app:assert_hittable(back_btn.id)
			app:click(back_btn.id)
			t.equal(#app:take_events(), 0)
			app:assert_route('Run(RunId("run-beta"))')
		end
	)
	t.screen("client_agent_wakes " .. mode .. " reaches the hundredth timer and cancels that exact ID", function(app)
		app[mode](app)
		local min_x = mode == "desktop" and 244 or nil
		app:open("client-home")
		app:open("agents")
		local entries = {}
		for n = 1, 100 do
			local id = "0199b283-f06a-722b-8c75-476700ee2" .. string.format("%03d", n)
			table.insert(entries, scheduled_entry("timer-" .. tostring(n), "Check inbox", 1700000200 + n, false, id))
		end
		publish(app, { agent_entry("beta", "run-beta", empty, entries) })
		open_timers(app, mode, min_x)
		local cancel = assert(find_row_button(app, "timer-100", "Cancel", min_x))
		app:scroll_into_view(cancel.id)
		app:assert_hittable(cancel.id)
		app:click(cancel.id)
		local confirm = assert(find_row_button(app, "timer-100", "Confirm cancel", min_x))
		app:scroll_into_view(confirm.id)
		app:assert_hittable(confirm.id)
		app:click(confirm.id)
		local sent = app:take_events()
		t.equal(#sent, 1)
		t.equal(
			sent[1].PluginAct.action,
			{ act = "for", agent = fixtures.actor("beta"), operation = { unschedule = entries[100].id } }
		)
	end)
end

t.screen("client_agent_wakes rejects stale confirmation and keeps item visible on rejection", function(app)
	app:desktop()
	local min_x = 244
	app:open("client-home")
	app:open("agents")
	publish(app, {
		agent_entry("alpha", "run-alpha", empty, {
			scheduled_entry("daily-digest", "Alpha digest", 1700000500, true, "0199b283-f06a-722b-8c75-476700ee0809"),
		}),
		agent_entry(
			"beta",
			"run-beta",
			{ trigger_entry("pr-poll", "github-prs", "5m") },
			{ scheduled_entry("daily-digest", "Original beta digest", 1700000600, true) }
		),
	})
	open_timers(app, "desktop", min_x)

	-- Open confirmation, then replace schedule -> confirmation auto-clears.
	local cancel_btn = find_row_button(app, "daily-digest", "Cancel", min_x)
	assert(cancel_btn ~= nil)
	app:click(cancel_btn.id)
	t.equal(find_button(app, "Confirm cancel", min_x) ~= nil, true)

	publish(app, {
		agent_entry("alpha", "run-alpha", empty, {
			scheduled_entry("daily-digest", "Alpha digest", 1700000500, true, "0199b283-f06a-722b-8c75-476700ee0809"),
		}),
		agent_entry("beta", "run-beta", { trigger_entry("pr-poll", "github-prs", "5m") }, {
			scheduled_entry(
				"daily-digest",
				"Original beta digest",
				1700000600,
				true,
				"0199b283-f06a-722b-8c75-476700ee0811"
			),
		}),
	})
	t.equal(find_button(app, "Confirm cancel", min_x), nil, "replacement must clear stale confirmation")

	-- Confirm cancel on replaced schedule, then reject -> pending clears and item remains visible.
	local cancel_again = find_row_button(app, "daily-digest", "Cancel", min_x)
	assert(cancel_again ~= nil)
	app:click(cancel_again.id)
	local confirm_again = find_button(app, "Confirm cancel", min_x)
	assert(confirm_again ~= nil)
	app:click(confirm_again.id)
	local events = app:take_events()
	t.equal(#events, 1)
	local req_id = events[1].PluginAct.request

	app:host_update({
		PluginActionFinished = {
			plugin = "heiko-agents",
			request = req_id,
			error = "Schedule busy",
		},
	})
	app:assert_layout_clean()
	t.equal(has_text(app, "Schedule busy", min_x), true)
	t.equal(has_text(app, "Cancelling...", min_x), false)
	t.equal(has_text(app, "daily-digest", min_x), true)
	t.equal(find_row_button(app, "daily-digest", "Cancel", min_x) ~= nil, true)
end)
