-- Ported Outputs read & local Open run screen (#306).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local BLOB_CANARY = "SECRET_BLOB_ID_NEVER_LEAK_306"
local HOST_PATH_CANARY = "/home/secret-user/private/Downloads"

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

local function make_output(run, path, title, note, at, version, saved)
	return {
		run = run,
		path = path,
		name = "summary.md",
		title = title,
		note = note,
		blob = {
			id = BLOB_CANARY .. "/" .. run,
			digest = "digest:" .. BLOB_CANARY,
			size_bytes = 4096,
		},
		size = 4096,
		at = at,
		version = version,
		state = saved ~= nil and "saved" or "handed",
		saved = saved,
	}
end

local function make_run(id, project, outputs)
	return {
		id = id,
		title = id,
		agent = "coder",
		model = "test",
		project = project,
		status = { Finished = "Stop" },
		turn = 1,
		items = empty,
		plan = empty,
		limits = { elapsed = { secs = 0, nanos = 0 } },
		usage = { tokens = 0, cost = 0, plugin_cost = 0 },
		context = { used = 0 },
		plugins = empty,
		plugin_states = {
			["heiko-outputs"] = {
				outputs = outputs,
			},
		},
		children = empty,
		origin = "Root",
		started = "just now",
		log = empty,
		cost_before = 0,
	}
end

local function find_open_buttons(app, min_x)
	local out = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == "Open run" and (min_x == nil or el.x >= min_x) then
			table.insert(out, el)
		end
	end
	return out
end

t.screen("client_outputs_read: identical names across runs, offline reorder, open second and Back", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("outputs-page")

	app:host_update(make_catalog({
		{ id = "heiko-agent", name = "heiko-agent", repos = empty, hidden = false },
		{ id = "other-project", name = "other-project", repos = empty, hidden = false },
	}))
	app:host_update({
		Run = make_run("run-alpha", "heiko-agent", {
			make_output("run-alpha", "reports/summary.md", "Summary report", "Alpha note", 200, 2, nil),
		}),
	})
	app:host_update({
		Run = make_run("run-beta", "heiko-agent", {
			make_output(
				"run-beta",
				"reports/summary.md",
				"Summary report",
				"Beta note",
				100,
				1,
				HOST_PATH_CANARY .. "/summary.md"
			),
		}),
	})
	app:host_update({
		Run = make_run("run-foreign", "other-project", {
			make_output("run-foreign", "reports/summary.md", "Foreign secret report", nil, 300, 1, nil),
		}),
	})
	app:take_events()

	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "Outputs", 244), true, "Outputs heading renders")
	t.equal(has_text(app, "Foreign secret report", 244), false, "foreign project outputs are excluded")
	t.equal(has_text(app, "Saved to ~/Downloads/summary.md", 244), true, "safe display-only saved label renders")
	t.equal(has_text(app, BLOB_CANARY, nil), false, "blob ID never leaks to UI")
	t.equal(has_text(app, HOST_PATH_CANARY, nil), false, "host filesystem path never leaks to UI")

	-- Simulate offline/stale cached projection and reorder outputs.
	app:host_update(make_catalog({
		{
			id = "heiko-agent",
			name = "heiko-agent",
			repos = empty,
			hidden = false,
			plugins = {
				["heiko-outputs"] = { stale = true },
			},
		},
		{ id = "other-project", name = "other-project", repos = empty, hidden = false },
	}))
	app:host_update({
		Run = make_run("run-beta", "heiko-agent", {
			make_output(
				"run-beta",
				"reports/summary.md",
				"Summary report",
				"Beta note",
				500,
				3,
				HOST_PATH_CANARY .. "/summary.md"
			),
		}),
	})
	app:take_events()

	t.equal(has_text(app, "Offline · showing cached outputs", 244), true, "stale cached badge renders")
	local open_btns = find_open_buttons(app, 244)
	t.equal(#open_btns, 2, "both identical-name runs render distinct Open run controls")
	assert(open_btns[1].id ~= open_btns[2].id, "distinct control keys for identical output names")

	-- Open the second row locally and confirm 0 host commands.
	app:assert_hittable(open_btns[2].id)
	app:click(open_btns[2].id)
	app:assert_route('Run(RunId("run-alpha"))')
	ui.quiet(app)

	-- Navigate Back and confirm Outputs route, stale badge, and clean layout return.
	app:key("alt+left")
	require_client_root(app)
	t.equal(has_text(app, "Outputs", 244), true, "returned to Outputs after Back")
	t.equal(has_text(app, "Offline · showing cached outputs", 244), true, "stale badge preserved after Back")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_outputs_read: stale click after project switch or revoked access cannot open foreign run", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("outputs-page")

	app:host_update(make_catalog({
		{ id = "heiko-agent", name = "heiko-agent", repos = empty, hidden = false },
		{ id = "other-project", name = "other-project", repos = empty, hidden = false },
	}))
	app:host_update({
		Run = make_run("run-alpha", "heiko-agent", {
			make_output("run-alpha", "reports/summary.md", "Summary report", nil, 200, 1, HOST_PATH_CANARY .. "/summary.md"),
		}),
	})
	app:host_update({
		Run = make_run("run-foreign", "other-project", {
			make_output("run-foreign", "reports/summary.md", "Foreign output", nil, 300, 1, nil),
		}),
	})
	app:take_events()
	require_client_root(app)

	-- Hide the active project (revoking access) and confirm Outputs renders denied state with no Open run button.
	app:host_update(make_catalog({
		{ id = "heiko-agent", name = "heiko-agent", repos = empty, hidden = true },
		{ id = "other-project", name = "other-project", repos = empty, hidden = false },
	}))
	app:take_events()
	t.equal(has_text(app, "Outputs are unavailable for this project.", 244), true, "denied state shown")
	t.equal(#find_open_buttons(app, 244), 0, "no Open run button offered when access is denied")
	t.equal(has_text(app, "Foreign output", 244), false, "foreign project output never shown")
	app:assert_layout_clean()
	ui.quiet(app)
end)
