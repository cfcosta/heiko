-- Ported cross-project Active work screen (#328).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, has_text, require_client_root =
	ui.click_button, ui.has_text, ui.assert_default_root

local TRANSCRIPT_SECRET = "SECRET_TRANSCRIPT_SHOULD_NOT_APPEAR_ON_ACTIVE"
local empty = json.decode("[]")

local function text_index(app, needle, min_x)
	for index, el in ipairs(app:elements()) do
		if el.text == needle and (min_x == nil or el.x >= min_x) then
			return index
		end
	end
	return nil
end

local function find_row_open_button(app, context, min_x)
	local elements = app:elements()
	local ctx_idx = nil
	for index, el in ipairs(elements) do
		if el.text == context and (min_x == nil or el.x >= min_x) then
			ctx_idx = index
			break
		end
	end
	if ctx_idx == nil then
		return nil
	end
	for index = ctx_idx - 1, 1, -1 do
		local el = elements[index]
		if el.kind == "button" and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
end

local function find_row_control_button(app, context, label, min_x)
	local elements = app:elements()
	local ctx_idx = nil
	for index, el in ipairs(elements) do
		if el.text == context and (min_x == nil or el.x >= min_x) then
			ctx_idx = index
			break
		end
	end
	if ctx_idx == nil then
		return nil
	end
	for index = ctx_idx + 1, #elements do
		local el = elements[index]
		if el.kind == "button" and el.text == label and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
end

local function make_catalog(projects)
	return {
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
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	}
end

local function make_run(id, title, project, issue, status, with_unread_reply)
	local items = { { User = TRANSCRIPT_SECRET } }
	if with_unread_reply then
		table.insert(items, { Text = "reply:" .. TRANSCRIPT_SECRET })
	end
	return {
		id = id,
		title = title,
		agent = "coder",
		model = "test",
		project = project,
		issue = issue,
		status = status,
		turn = 1,
		items = items,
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

local function seed_cross_project(app)
	app:host_update(make_catalog({
		{ id = "alpha", name = "alpha", repos = empty, hidden = false },
		{ id = "beta", name = "beta", repos = empty, hidden = false },
	}))
	app:host_update({
		Run = make_run(
			"beta-wait",
			"Shared run title",
			"beta",
			"#42",
			{ Finished = { Error = "needs attention" } },
			true
		),
	})
	app:host_update({
		Run = make_run("alpha-work", "Shared run title", "alpha", "#10", "Running", false),
	})
	app:host_update({
		Run = make_run("beta-work", "Shared run title", "beta", "#22", "Running", false),
	})
	app:host_update({
		Run = make_run("alpha-idle", "Shared run title", "alpha", "#30", { Finished = "Stop" }, false),
	})
	app:host_update({
		Run = make_run("beta-idle", "Shared run title", "beta", "#99", { Finished = "Stop" }, false),
	})
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_active_work " .. mode .. " orders lanes, moves run to waiting, opens by semantic ID, preserves Back and NewRun project",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-inbox")
			app:open("active")
			seed_cross_project(app)
			app:take_events()
			require_client_root(app)
			app:assert_route("Active")
			app:assert_layout_clean()

			-- Transcript content must never appear in the Active work projection.
			t.equal(has_text(app, TRANSCRIPT_SECRET, nil), false, "transcript omitted from Active work")

			-- Lane order: Needs you -> Working -> Idle, with project and issue context.
			local pos_wait = text_index(app, "Needs you (1)", min_x)
			local pos_work = text_index(app, "Working (2)", min_x)
			local pos_idle = text_index(app, "Idle (2)", min_x)
			assert(pos_wait ~= nil and pos_work ~= nil and pos_idle ~= nil, "expected all three lanes")
			assert(pos_wait < pos_work, "Needs you must appear before Working")
			assert(pos_work < pos_idle, "Working must appear before Idle")
			t.equal(has_text(app, "beta · #42", min_x), true, "project and issue context rendered")
			t.equal(has_text(app, "alpha · #10", min_x), true, "second project and issue context rendered")

			-- Move alpha-work to waiting (Interrupted -> Needs you).
			app:host_update({
				Run = make_run("alpha-work", "Shared run title", "alpha", "#10", "Interrupted", false),
			})
			app:assert_layout_clean()
			local moved_wait = text_index(app, "Needs you (2)", min_x)
			local moved_work = text_index(app, "Working (1)", min_x)
			assert(moved_wait ~= nil and moved_work ~= nil and moved_wait < moved_work, "moved run entered Needs you")

			-- Open beta-idle (despite identical titles across projects).
			local target = find_row_open_button(app, "beta · #99", min_x)
			assert(target ~= nil, "expected open button for beta-idle")
			app:assert_hittable(target.id)
			app:click(target.id)
			app:assert_route('Run(RunId("beta-idle"))')

			-- Navigating to NewRun inherits the opened run's project (beta).
			click_button(app, "New run")
			app:assert_route("NewRun")
			ui.click(app, "composer-input")
			app:type("follow up")
			ui.click(app, "composer-submit")
			local launched = ui.events(app, "NewRun")
			t.equal(#launched, 1, "NewRun emitted once")
			t.equal(launched[1].project, "beta", "NewRun destination inherits beta project")
		end
	)
end

t.screen("client_active_work close and late status update do not resurrect closed rows", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("active")
	seed_cross_project(app)
	app:take_events()
	require_client_root(app)
	app:assert_route("Active")
	app:assert_layout_clean()

	-- Stop a live run emits Cancel.
	local stop_btn = find_row_control_button(app, "beta · #22", "Stop", 244)
	assert(stop_btn ~= nil, "expected Stop control for live run beta-work")
	app:click(stop_btn.id)
	local stop_events = app:take_events()
	t.equal(#stop_events, 1, "Stop emits one event")
	assert(stop_events[1].Cancel ~= nil, "expected Cancel event")
	t.equal(stop_events[1].Cancel.run, "beta-work")

	-- Close a finished run emits CloseRun and removes the row.
	local close_btn = find_row_control_button(app, "beta · #42", "Close", 244)
	assert(close_btn ~= nil, "expected Close control for finished run beta-wait")
	app:click(close_btn.id)
	local close_events = app:take_events()
	t.equal(#close_events, 1, "Close emits one event")
	assert(close_events[1].CloseRun ~= nil, "expected CloseRun event")
	t.equal(close_events[1].CloseRun.run, "beta-wait")
	t.equal(has_text(app, "beta · #42", 244), false, "closed row removed from Active work")

	-- Late status update cannot resurrect the closed row or navigate away.
	app:host_update({
		Run = make_run("beta-wait", "Shared run title", "beta", "#42", "Running", false),
	})
	app:assert_route("Active")
	t.equal(has_text(app, "beta · #42", 244), false, "late update must not resurrect closed row")
	ui.quiet(app)

	-- Hiding beta removes its remaining rows cleanly without selecting adjacent project.
	app:host_update(make_catalog({
		{ id = "alpha", name = "alpha", repos = empty, hidden = false },
		{ id = "beta", name = "beta", repos = empty, hidden = true },
	}))
	app:assert_route("Active")
	t.equal(has_text(app, "beta · #99", 244), false, "hidden project idle run removed")
	t.equal(has_text(app, "beta · #22", 244), false, "hidden project live run removed")
	t.equal(has_text(app, "alpha · #10", 244), true, "visible project run remains")
	app:assert_layout_clean()
end)

t.screen("client_active_work preserves empty state and legacy opt-in boundary", function(app)
	app:desktop()
	app:open("active")
	t.equal(app:root().kind, "native", "legacy active screen stays on native root without opt-in")

	app:open("client-inbox")
	app:open("active")
	app:host_update(make_catalog({
		{ id = "heiko", name = "heiko", repos = empty, hidden = false },
	}))
	require_client_root(app)
	app:assert_route("Active")
	t.equal(has_text(app, "No run is open in any project.", 244), true, "empty state copy shown")
	app:assert_layout_clean()
end)
