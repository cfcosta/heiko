local t = require("heiko").test

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#154 pending move names the submitted target on " .. mode, function(app)
		app[mode](app)
		app:open("workspace-dirty")
		app:take_events()
		app:assert_hittable("ws-btn-move-to-run")
		app:click("ws-btn-move-to-run")
		local nextTarget = "ws-pick-target-mutants-triage"
		app:assert_hittable(nextTarget)
		app:click(nextTarget)
		local events = app:take_events()
		t.equal(#events, 1)
		t.equal(events[1].MoveWorkspaceToRun.target_run, "retry-after")
		app:assert_text("Moving changes to retry-after")
		app:assert_text("Moving to retry-after")
		app[mode == "phone" and "desktop" or "phone"](app)
		app:assert_text("Moving changes to retry-after")
		app:assert_text("Moving to retry-after")
		t.equal(#app:take_events(), 0)

		local first = events[1].MoveWorkspaceToRun
		app:host_update({ ProjectWorkspaceRejected = {
			project = first.project, operation = "move", request = first.request, error = "offline",
		} })
		app:assert_text("Move to mutants-triage")
		app:assert_hittable("ws-btn-move-to-run")
		app:click("ws-btn-move-to-run")
		local retry = app:take_events()
		t.equal(#retry, 1)
		t.equal(retry[1].MoveWorkspaceToRun.target_run, "mutants-triage")
		app:assert_text("Moving changes to mutants-triage")
		app:assert_text("Moving to mutants-triage")
	end)
end
