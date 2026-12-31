-- Ported Outputs save destination and phone offline behavior (#308).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local make_run = fixtures.outputs_run
local make_catalog = fixtures.owner_catalog
local find_button, has_text, require_client_root =
	ui.find_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")
local HOST_PATH_CANARY = "/home/secret-user/private/Downloads"

local function make_output(run, path, title, at, version, saved)
	return {
		run = run,
		path = path,
		name = "summary  file.md",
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

local function save_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-luau-plugins" then
			table.insert(out, ev.PluginAct)
		end
	end
	return out
end

t.screen(
	"client_outputs_destination: explicit host destination, confirm flow, offline block, reconnect, and desktop/phone layout",
	function(app)
		app:desktop()
		app:open("client-home")
		app:open("outputs-page")

		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "host-desk-308",
			host_label = "cfcosta-desk",
		}) }))
		app:host_update({
			Run = make_run("run-alpha", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
				make_output("run-alpha", "reports/summary  file.md", "Summary report", 200, 2, nil),
			}),
		})
		app:take_events()

		require_client_root(app)
		app:assert_layout_clean()
		t.equal(
			has_text(app, "Saves to ~/Downloads on cfcosta-desk", 244),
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
			has_text(app, "Save reports/summary  file.md (v2) to ~/Downloads on cfcosta-desk?", 244),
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
		t.equal(has_text(app,"Saves to ~/Downloads on cfcosta-desk (not this phone)"),true,"phone identifies the destination computer")
		local phone_save = find_button(app, "Save on cfcosta-desk")
		assert(phone_save ~= nil, "phone: Save on cfcosta-desk button visible")
		app:click(phone_save.id)
		app:assert_layout_clean()
		local confirm_btn = find_button(app, "Confirm save to ~/Downloads on cfcosta-desk")
		assert(confirm_btn ~= nil, "phone: native confirm Save button visible")
		app:click(confirm_btn.id)

		local sent = save_events(app:take_events())
		t.equal(#sent, 1, "native confirmation emits exactly one heiko-outputs PluginAct")
		t.equal(sent[1].action.act, "page_action")
		t.equal(sent[1].action.plugin, "heiko-outputs")
		t.equal(sent[1].action.scope, { owner = "agent-0199b283-f06a-722b-8c75-476700ee1000" })
		t.equal(sent[1].action.action, "save", "action is save")
		t.equal(sent[1].action.args.run, "run-alpha", "exact run pinned")
		t.equal(sent[1].action.args.path, "reports/summary  file.md", "exact path pinned")
		t.equal(sent[1].action.args.version, 2, "exact version pinned")
		t.equal(sent[1].action.args.destination, nil, "the host chooses the Downloads path")
		assert(type(sent[1].request) == "string" and sent[1].request ~= "", "operation_id attached")

		-- Complete save -> shows host + version receipt.
		app:host_update({
			PluginActionFinished = {
				plugin = "heiko-luau-plugins",
				request = sent[1].request,
				error = nil,
			},
		})
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary  file.md on cfcosta-desk (v2)"),
			false,
			"the client cannot guess the file name from a successful action"
		)
		local saved = make_output("run-alpha", "reports/summary  file.md", "Summary report", 200, 2, HOST_PATH_CANARY .. "/summary  file (2).md")
		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "host-desk-308",
			host_label = "cfcosta-desk",
			outputs = { saved },
		}) }))
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary  file (2).md on cfcosta-desk (v2)"),
			true,
			"the receipt shows the name chosen by the host even when run history is stale"
		)
		t.equal(has_text(app, HOST_PATH_CANARY), false, "the receipt hides the private home directory")

		-- Go offline -> Save disabled with explicit unavailable copy and 0 queued events.
		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "host-desk-308",
			host_label = "cfcosta-desk",
			offline = true,
		}) }))
		app:take_events()
		t.equal(
			has_text(
				app,
				"Offline · Save unavailable — ~/Downloads on cfcosta-desk cannot be reached"
			),
			true,
			"explicit offline notice shown"
		)
		t.equal(find_button(app, "Save on cfcosta-desk"), nil, "Save button disabled while offline")
		app:assert_layout_clean()

		-- Reconnect -> Save control returns cleanly.
		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "host-desk-308",
			host_label = "cfcosta-desk",
			offline = false,
		}) }))
		app:take_events()
		assert(find_button(app, "Save on cfcosta-desk") ~= nil, "Save button returns on reconnect")
		app:assert_layout_clean()
	end
)

t.screen(
	"client_outputs_destination: denied file grant, stale version isolation, and uncertain result needs review",
	function(app)
		app:desktop()
		app:open("client-home")
		app:open("outputs-page")

		-- 1. Denied file grant blocks Save immediately.
		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "host-desk-308",
			host_label = "cfcosta-desk",
			file_grant = false,
		}) }))
		app:host_update({
			Run = make_run("run-alpha", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
				make_output("run-alpha", "reports/summary  file.md", "Summary report", 200, 1, nil),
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
		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "host-desk-308",
			host_label = "cfcosta-desk",
			file_grant = true,
		}) }))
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
			Run = make_run("run-alpha", "agent-0199b283-f06a-722b-8c75-476700ee1000", {
				make_output("run-alpha", "reports/summary  file.md", "Summary report", 300, 2, nil),
			}),
		})
		app:host_update({
			PluginActionFinished = {
				plugin = "heiko-luau-plugins",
				request = sent_v1[1].request,
				error = nil,
			},
		})
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary  file.md on cfcosta-desk (v1)", 244),
			false,
			"stale v1 completion must not mark v2 saved"
		)
		t.equal(
			has_text(app, "Saved to ~/Downloads/summary  file.md on cfcosta-desk (v2)", 244),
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
				plugin = "heiko-luau-plugins",
				request = sent_v2[1].request,
				error = "uncertain: host disconnected after write",
			},
		})
		t.equal(
			has_text(app, "Needs review on cfcosta-desk: uncertain: host disconnected after write", 244),
			true,
			"uncertain completion maps to Needs review"
		)
		-- A late result cannot complete a retry. A different computer with
		-- the same display name cannot inherit a pending approval either.
		local retry = assert(find_button(app, "Retry save on cfcosta-desk", 244))
		app:click(retry.id)
		app:host_update(make_catalog({ fixtures.outputs_owner({
			host_id = "other-host",
			host_label = "cfcosta-desk",
		}) }))
		t.equal(find_button(app, "Confirm save to ~/Downloads on cfcosta-desk", 244), nil)
		t.equal(#save_events(app:take_events()), 0)
		app:click(assert(find_button(app, "Save on cfcosta-desk", 244)).id)
		app:click(assert(find_button(app, "Confirm save to ~/Downloads on cfcosta-desk", 244)).id)
		local next_save = save_events(app:take_events())
		t.equal(#next_save, 1)
		assert(next_save[1].request ~= sent_v2[1].request)
		app:host_update({
			PluginActionFinished = {
				plugin = "heiko-luau-plugins",
				request = sent_v2[1].request,
			},
		})
		t.equal(has_text(app, "Saving to ~/Downloads on cfcosta-desk…", 244), true)
		app:assert_layout_clean()
	end
)
