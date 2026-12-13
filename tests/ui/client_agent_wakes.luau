-- Ported agent wake schedules and cancel selected scheduled item (#363).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local SECRET_CANARY = "SECRET_WAKES_KEY_MUST_NOT_LEAK_363"
local empty = json.decode("[]")

local function seed_projects()
	return {
		{ id = "home", name = "Home", repos = empty, hidden = false },
		{
			id = "proj-alpha",
			name = "alpha",
			repos = empty,
			hidden = false,
			plugins = { ["heiko-agents"] = { agent = "alpha" } },
		},
		{
			id = "proj-beta",
			name = "beta",
			repos = empty,
			hidden = false,
			plugins = { ["heiko-agents"] = { agent = "beta" } },
		},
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

local function trigger_entry(name, source, every)
	return {
		name = name,
		kind = { kind = "poll", source = source, every = every },
		next = 1700000300,
		last = 1700000000,
	}
end

local function scheduled_entry(name, note, next_sec, repeating)
	local when = if repeating
		then { kind = "daily", at = "09:00", days = { "Mon", "Fri" } }
		else { kind = "once", at = next_sec }
	return {
		name = name,
		note = note,
		when = when,
		next = next_sec,
	}
end

local function agent_entry(name, chat, triggers, scheduled)
	return {
		name = name,
		purpose = "Agent " .. name,
		status = { state = "waiting" },
		triggers = triggers,
		versions = empty,
		used_today = 0,
		cap_today = 1000000,
		queued = 0,
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = {
			{ name = "API_KEY", set = true, value = SECRET_CANARY },
		},
		notices = empty,
		scheduled = scheduled,
	}
end

local function publish(app, agents)
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = seed_projects(),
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

local function find_button(app, label, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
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

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_agent_wakes " .. mode .. " navigates preview to full list, cancels second agent schedule, refreshes, and goes Back",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-inbox")
			app:open("agents")
			publish(app, {
				agent_entry(
					"alpha",
					"run-alpha",
					{ trigger_entry("alpha-poll", "github", "10m") },
					{ scheduled_entry("daily-digest", "Alpha digest", 1700000500, true) }
				),
				agent_entry(
					"beta",
					"run-beta",
					{ trigger_entry("pr-poll", "github-prs", "5m") },
					{ scheduled_entry("daily-digest", "Beta digest", 1700000600, true) }
				),
			})
			app:host_update({ Run = make_run("run-alpha", "proj-alpha") })
			app:host_update({ Run = make_run("run-beta", "proj-beta") })
			app:take_events()

			require_client_root(app)
			app:assert_layout_clean()

			-- Open beta's agent conversation -> inspector preview shows beta's wakes.
			local open_beta = find_row_button(app, "beta", "Open chat", min_x)
			assert(open_beta ~= nil, "expected Open chat button for beta")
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
			t.equal(has_text(app, "beta / What wakes it", min_x), true)
			t.equal(has_text(app, "daily-digest", min_x), true)
			t.equal(has_text(app, SECRET_CANARY, nil), false, "secret values must never leak")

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
			t.equal(events[1].PluginAct.action, {
				act = "unschedule",
				agent = "beta",
				name = "daily-digest",
			})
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
				agent_entry(
					"alpha",
					"run-alpha",
					{ trigger_entry("alpha-poll", "github", "10m") },
					{ scheduled_entry("daily-digest", "Alpha digest", 1700000500, true) }
				),
				agent_entry(
					"beta",
					"run-beta",
					{ trigger_entry("pr-poll", "github-prs", "5m") },
					empty
				),
			})
			app:assert_layout_clean()
			t.equal(has_text(app, "daily-digest", min_x), false)

			-- Back returns to beta's run with 0 host events.
			local back_btn = find_button(app, "Back", min_x)
			assert(back_btn ~= nil, "expected Back button on full wakes page")
			app:assert_hittable(back_btn.id)
			app:click(back_btn.id)
			t.equal(#app:take_events(), 0)
			app:assert_route('Run(RunId("run-beta"))')
		end
	)
end

t.screen("client_agent_wakes rejects stale confirmation and keeps item visible on rejection", function(app)
	app:desktop()
	local min_x = 244
	app:open("client-inbox")
	app:open("agents")
	publish(app, {
		agent_entry(
			"alpha",
			"run-alpha",
			empty,
			{ scheduled_entry("daily-digest", "Alpha digest", 1700000500, true) }
		),
		agent_entry(
			"beta",
			"run-beta",
			{ trigger_entry("pr-poll", "github-prs", "5m") },
			{ scheduled_entry("daily-digest", "Original beta digest", 1700000600, true) }
		),
	})
	app:host_update({ Run = make_run("run-beta", "proj-beta") })
	app:take_events()

	local open_beta = find_row_button(app, "beta", "Open chat", min_x)
	assert(open_beta ~= nil)
	app:click(open_beta.id)
	local see_all = find_button(app, "See all", nil)
	assert(see_all ~= nil)
	app:click(see_all.id)
	app:take_events()

	-- Open confirmation, then replace schedule -> confirmation auto-clears.
	local cancel_btn = find_row_button(app, "daily-digest", "Cancel", min_x)
	assert(cancel_btn ~= nil)
	app:click(cancel_btn.id)
	t.equal(find_button(app, "Confirm cancel", min_x) ~= nil, true)

	publish(app, {
		agent_entry(
			"alpha",
			"run-alpha",
			empty,
			{ scheduled_entry("daily-digest", "Alpha digest", 1700000500, true) }
		),
		agent_entry(
			"beta",
			"run-beta",
			{ trigger_entry("pr-poll", "github-prs", "5m") },
			{ scheduled_entry("daily-digest", "Replaced beta digest", 1700000900, false) }
		),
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
	t.equal(has_text(app, "Cancelling...", min_x), false)
	t.equal(has_text(app, "daily-digest", min_x), true)
	t.equal(find_row_button(app, "daily-digest", "Cancel", min_x) ~= nil, true)
end)
