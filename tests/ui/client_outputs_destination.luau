-- Ported Outputs save destination and phone offline behavior (#308).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, has_text, require_client_root =
	ui.find_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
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

local function make_output(run, path, title, at, version, saved)
	return {
		run = run,
		path = path,
		name = "summary.md",
		title = title,
		blob = {
			id = "SECRET_BLOB_308/" .. run,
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

local function save_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-outputs" then
			table.insert(out, ev.PluginAct)
		end
	end
	return out
end

t.screen(
	"client_outputs_destination: explicit host destination, confirm flow, offline block, reconnect, and desktop/phone layout",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("outputs-page")

		app:host_update(make_catalog({
			{
				id = "heiko-agent",
				name = "heiko-agent",
				repos = empty,
				hidden = false,
				plugins = {
					["heiko-outputs"] = {
						host_id = "host-desk-308",
						host_label = "cfcosta-desk",
					},
				},
			},
		}))
		app:host_update({
			Run = make_run("run-alpha", "heiko-agent", {
				make_output("run-alpha", "reports/summary.md", "Summary report", 200, 2, nil),
			}),
		})
		app:take_events()

		require_client_root(app)
		app:assert_layout_clean()
		t.equal(
			has_text(app, "Saves to ~/Downloads on cfcosta-desk (not this phone)", 244),
			true,
			"explicit host destination notice renders on desktop"
		)
		t.equal(has_text(app, HOST_PATH_CANARY, nil), false, "raw host path never leaks")

		-- Request save opens confirmation banner without dispatching any host request yet.
		local save_btn = find_button(app, "Save on cfcosta-desk", 244)
		assert(save_btn ~= nil, "Save on cfcosta-desk button visible")
		app:assert_hittable(save_btn.id)
		app:click(save_btn.id)
		t.equal(#save_events(app:take_events()), 0, "RequestSave emits 0 host requests before confirmation")
		t.equal(
			has_text(app, "Save reports/summary.md (v2) to ~/Downloads on cfcosta-desk?", 244),
			true,
			"confirm prompt names exact file, version, and host destination"
		)

		-- Cancel clears pending confirmation with 0 host requests.
		local cancel_btn = find_button(app, "Cancel save", 244)
		assert(cancel_btn ~= nil, "Cancel button visible")
		app:click(cancel_btn.id)
		t.equal(#save_events(app:take_events()), 0, "Cancel emits 0 host requests")

		-- Resize to phone viewport (390x844), confirm via trusted native slot -> emits exactly 1 save.
		app:resize(390, 844)
		app:assert_layout_clean()
		local phone_save = find_button(app, "Save on cfcosta-desk")
		assert(phone_save ~= nil, "phone: Save on cfcosta-desk button visible")
		app:click(phone_save.id)
		app:assert_layout_clean()
		local confirm_btn = find_button(app, "Confirm save to ~/Downloads on cfcosta-desk")
		assert(confirm_btn ~= nil, "phone: native confirm Save button visible")
		app:click(confirm_btn.id)

		local sent = save_events(app:take_events())
		t.equal(#sent, 1, "native confirmation emits exactly one heiko-outputs PluginAct")
		t.equal(sent[1].action.action, "save", "action is save")
		t.equal(sent[1].action.args.run, "run-alpha", "exact run pinned")
		t.equal(sent[1].action.args.path, "reports/summary.md", "exact path pinned")
		t.equal(sent[1].action.args.version, 2, "exact version pinned")
		t.equal(sent[1].action.args.host_id, "host-desk-308", "exact host_id pinned")
		assert(type(sent[1].request) == "string" and sent[1].request ~= "", "operation_id attached")

		-- Complete save -> shows host + version receipt.
		app:host_update({
			PluginActionFinished = {
				plugin = "heiko-outputs",
				request = sent[1].request,
				error = nil,
			},
		})
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary.md on cfcosta-desk (v2)"),
			true,
			"saved receipt names host and version"
		)

		-- Go offline -> Save disabled with explicit unavailable copy and 0 queued events.
		app:host_update(make_catalog({
			{
				id = "heiko-agent",
				name = "heiko-agent",
				repos = empty,
				hidden = false,
				plugins = {
					["heiko-outputs"] = {
						host_id = "host-desk-308",
						host_label = "cfcosta-desk",
						offline = true,
					},
				},
			},
		}))
		app:take_events()
		t.equal(
			has_text(
				app,
				"Offline · Save unavailable — ~/Downloads on cfcosta-desk cannot be reached (not queued offline)"
			),
			true,
			"explicit offline notice shown"
		)
		t.equal(find_button(app, "Save on cfcosta-desk"), nil, "Save button disabled while offline")
		app:assert_layout_clean()

		-- Reconnect -> Save control returns cleanly.
		app:host_update(make_catalog({
			{
				id = "heiko-agent",
				name = "heiko-agent",
				repos = empty,
				hidden = false,
				plugins = {
					["heiko-outputs"] = {
						host_id = "host-desk-308",
						host_label = "cfcosta-desk",
						offline = false,
					},
				},
			},
		}))
		app:take_events()
		assert(find_button(app, "Save on cfcosta-desk") ~= nil, "Save button returns on reconnect")
		app:assert_layout_clean()
	end
)

t.screen(
	"client_outputs_destination: denied file grant, stale version isolation, and uncertain result needs review",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("outputs-page")

		-- 1. Denied file grant blocks Save immediately.
		app:host_update(make_catalog({
			{
				id = "heiko-agent",
				name = "heiko-agent",
				repos = empty,
				hidden = false,
				plugins = {
					["heiko-outputs"] = {
						host_id = "host-desk-308",
						host_label = "cfcosta-desk",
						file_grant = false,
					},
				},
			},
		}))
		app:host_update({
			Run = make_run("run-alpha", "heiko-agent", {
				make_output("run-alpha", "reports/summary.md", "Summary report", 200, 1, nil),
			}),
		})
		app:take_events()
		require_client_root(app)
		t.equal(
			has_text(app, "Save unavailable — access to ~/Downloads on cfcosta-desk is denied", 244),
			true,
			"denied file grant message renders"
		)
		t.equal(find_button(app, "Save on cfcosta-desk", 244), nil, "no Save button when file grant is revoked")

		-- 2. Restore grant, start save on v1, advance to v2 before v1 finishes -> v2 must NOT be marked saved.
		app:host_update(make_catalog({
			{
				id = "heiko-agent",
				name = "heiko-agent",
				repos = empty,
				hidden = false,
				plugins = {
					["heiko-outputs"] = {
						host_id = "host-desk-308",
						host_label = "cfcosta-desk",
						file_grant = true,
					},
				},
			},
		}))
		app:take_events()
		local save_v1 = find_button(app, "Save on cfcosta-desk", 244)
		assert(save_v1 ~= nil, "Save button visible after grant restored")
		app:click(save_v1.id)
		local confirm_v1 = find_button(app, "Confirm save to ~/Downloads on cfcosta-desk", 244)
		assert(confirm_v1 ~= nil, "confirm button visible for v1")
		app:click(confirm_v1.id)
		local sent_v1 = save_events(app:take_events())
		t.equal(#sent_v1, 1, "v1 save dispatched")

		app:host_update({
			Run = make_run("run-alpha", "heiko-agent", {
				make_output("run-alpha", "reports/summary.md", "Summary report", 300, 2, nil),
			}),
		})
		app:host_update({
			PluginActionFinished = {
				plugin = "heiko-outputs",
				request = sent_v1[1].request,
				error = nil,
			},
		})
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary.md on cfcosta-desk (v1)", 244),
			false,
			"stale v1 completion must not mark v2 saved"
		)
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary.md on cfcosta-desk (v2)", 244),
			false,
			"v2 must remain unsaved after stale v1 completion"
		)

		-- 3. Uncertain result on v2 maps to Needs review with Retry save control.
		local save_v2 = find_button(app, "Save on cfcosta-desk", 244)
		assert(save_v2 ~= nil, "Save button visible for v2")
		app:click(save_v2.id)
		local confirm_v2 = find_button(app, "Confirm save to ~/Downloads on cfcosta-desk", 244)
		assert(confirm_v2 ~= nil, "confirm button visible for v2")
		app:click(confirm_v2.id)
		local sent_v2 = save_events(app:take_events())
		t.equal(#sent_v2, 1, "v2 save dispatched")

		app:host_update({
			PluginActionFinished = {
				plugin = "heiko-outputs",
				request = sent_v2[1].request,
				error = "uncertain: host disconnected after write",
			},
		})
		t.equal(
			has_text(app, "Needs review on cfcosta-desk: uncertain: host disconnected after write", 244),
			true,
			"uncertain completion maps to Needs review"
		)
		assert(find_button(app, "Retry save on cfcosta-desk", 244) ~= nil, "Retry save button offered after Needs review")
		app:assert_layout_clean()
	end
)
