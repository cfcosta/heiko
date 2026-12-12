local t = require("heiko").test

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#154 pending move names the submitted target on " .. mode, function(app)
		app[mode](app)
		app:open("workspace-dirty")
		app:take_events()
		app:assert_hittable("ws-btn-move-to-run")
		app:click("ws-btn-move-to-run")
		local nextTarget = "ws-pick-target-mutants-triage"
		if pcall(function() app:assert_hittable(nextTarget) end) then app:click(nextTarget) end
		local events = app:take_events()
		t.equal(#events, 1)
		t.equal(events[1].MoveWorkspaceToRun.target_run, "retry-after")
		app:assert_text("Moving changes to retry-after")
		app:assert_text("Moving to retry-after")
	end)
end
