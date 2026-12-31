-- Ported Outputs read & local Open run screen (#306).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local make_run = fixtures.outputs_run
local make_catalog = fixtures.owner_catalog
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local BLOB_CANARY = "SECRET_BLOB_ID_NEVER_LEAK_306"
local HOST_PATH_CANARY = "/home/secret-user/private/Downloads"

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
	app:open("client-home")
	app:open("outputs-page")

	app:host_update(make_catalog({
		fixtures.outputs_owner(),
		{ id = fixtures.scope("beta"), name = "other-owner" },
	}))
	app:host_update({
		Run = make_run("run-alpha", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
			make_output("run-alpha", "reports/summary.md", "Summary report", "Alpha note", 200, 2, nil),
		}),
	})
	app:host_update({
		Run = make_run("run-beta", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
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
		Run = make_run("run-foreign", fixtures.scope("beta"), {
			make_output("run-foreign", "reports/summary.md", "Foreign secret report", nil, 300, 1, nil),
		}),
	})
	app:take_events()

	require_client_root(app)
	app:assert_layout_clean()
	t.equal(has_text(app, "Outputs", 244), true, "Outputs heading renders")
	t.equal(has_text(app, "Foreign secret report", 244), false, "foreign owner outputs are excluded")
	t.equal(has_text(app, "Saved to ~/Downloads/summary.md on this computer (v1)", 244), true, "safe display-only saved label renders")
	t.equal(has_text(app, BLOB_CANARY, nil), false, "blob ID never leaks to UI")
	t.equal(has_text(app, HOST_PATH_CANARY, nil), false, "host filesystem path never leaks to UI")

	-- Simulate offline/stale cached projection and reorder outputs.
	app:host_update(make_catalog({
		fixtures.outputs_owner({ stale = true }),
		{ id = fixtures.scope("beta"), name = "other-owner" },
	}))
	app:host_update({
		Run = make_run("run-beta", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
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

t.screen("client_outputs_read: stale click after owner switch or revoked access cannot open foreign run", function(app)
	app:desktop()
	app:open("client-home")
	app:open("outputs-page")

	app:host_update(make_catalog({
		fixtures.outputs_owner(),
		{ id = fixtures.scope("beta"), name = "other-owner" },
	}))
	app:host_update({
		Run = make_run("run-alpha", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
			make_output("run-alpha", "reports/summary.md", "Summary report", nil, 200, 1, HOST_PATH_CANARY .. "/summary.md"),
		}),
	})
	app:host_update({
		Run = make_run("run-foreign", fixtures.scope("beta"), {
			make_output("run-foreign", "reports/summary.md", "Foreign output", nil, 300, 1, nil),
		}),
	})
	app:take_events()
	require_client_root(app)

	-- The agent whose page this is left the catalog: its page closes, and
	-- another agent's outputs never take its place.
	app:host_update(make_catalog({
		{ id = fixtures.scope("beta"), name = "other-owner" },
	}))
	app:take_events()
	app:assert_route("Home")
	t.equal(app:active_owner(), fixtures.scope("beta"))
	t.equal(has_text(app, "Summary report", 244), false, "the departed agent's output is gone")
	t.equal(has_text(app, "Foreign output", 244), false, "foreign owner output never shown")
	app:assert_layout_clean()
	ui.quiet(app)
end)

t.screen("client_outputs_read: a run cannot publish another owner's output", function(app)
	app:desktop()
	app:open("client-home")
	app:open("outputs-page")
	local peer = fixtures.scope("beta")
	app:host_update(make_catalog({
		fixtures.outputs_owner(),
		{ id = peer, name = "Reviewer" },
	}))
	app:host_update({ Run = make_run("foreign", peer, empty) })
	app:host_update({
		Run = make_run("mine", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
			make_output("foreign", "private.md", "Mismatched session", nil, 100, 1, nil),
			make_output("mine", "public.md", "Valid handover", nil, 200, 1, nil),
		}),
	})
	require_client_root(app)
	t.equal(has_text(app, "Valid handover", 244), true)
	t.equal(has_text(app, "Mismatched session", 244), false)
	t.equal(#find_open_buttons(app, 244), 1)
	app:assert_layout_clean()
	ui.quiet(app)
end)
