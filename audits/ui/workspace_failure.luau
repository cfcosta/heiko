local t = require("heiko").test
local cases = {
	{ "ws-btn-move-to-run", "MoveWorkspaceToRun", "Could not move changes to the run" },
	{ "ws-btn-start-new-run", "StartRunFromWorkspace", "Could not start a new run from Workspace" },
}

local function switch(app, project)
	app:click("project-" .. project)
	app:click("nav-workspace")
	app:assert_route("Workspace")
end

for _, case in ipairs(cases) do
	local button, event, title = case[1], case[2], case[3]
	t.screen("#153 one rejection cannot release both projects for " .. event, function(app)
		app:desktop()
		app:open("workspace-dirty")
		local function send(project)
			app:take_events()
			app:assert_hittable(button)
			app:click(button)
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1][event].project, project)
			t.equal(pcall(function() app:assert_hittable(button) end), false)
		end

		send("heiko-agent")
		switch(app, "docbert")
		app:host_update({ ProjectWorkspace = {
			project = "docbert", revision = 50, repo_names = { "docbert" },
			dirty_files = { { repo = "docbert", path = "f.rs", kind = "added", added = 1, removed = 0 } },
			runs = { { run = "docbert-main", title = "B", status = "in_progress", running = false,
				excluded = false, conflicted = false } },
		} })
		if event == "MoveWorkspaceToRun" then app:click("ws-pick-target-docbert-main") end
		send("docbert")
		app:host_update({ Alert = { title = title, message = "one failure" } })

		local released = {}
		for _, project in ipairs({ "docbert", "heiko-agent" }) do
			if project == "heiko-agent" then switch(app, project) end
			if pcall(function() app:assert_hittable(button) end) then
				app:assert_text("one failure")
				table.insert(released, project)
			end
		end
		t.equal(#released <= 1, true, "released " .. table.concat(released, ", "))
	end)
end
