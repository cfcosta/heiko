local t = require("heiko").test
local cases = {
	{ "ws-btn-move-to-run", "MoveWorkspaceToRun", "move" },
	{ "ws-btn-start-new-run", "StartRunFromWorkspace", "extract" },
}

local function switch(app, project)
	app:click("project-" .. project)
	app:click("nav-workspace")
	app:assert_route("Workspace")
end

for _, case in ipairs(cases) do
	local button, event, operation = case[1], case[2], case[3]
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
			local sent = events[1][event]
			t.equal(type(sent.request), "string")
			return sent
		end

		local first = send("heiko-agent")
		switch(app, "docbert")
		app:host_update({ ProjectWorkspace = {
			project = "docbert", revision = 50, repo_names = { "docbert" },
			dirty_files = { { repo = "docbert", path = "f.rs", kind = "added", added = 1, removed = 0 } },
			runs = { { run = "docbert-main", title = "B", status = "in_progress", running = false,
				excluded = false, conflicted = false } },
		} })
		if event == "MoveWorkspaceToRun" then app:click("ws-pick-target-docbert-main") end
		local peer = send("docbert")
		local function reject(project, request)
			app:host_update({ ProjectWorkspaceRejected = {
				project = project, operation = operation, request = request, error = "one failure",
			} })
		end
		local function still_pending()
			t.equal(pcall(function() app:assert_hittable(button) end), false)
			app:take_events()
			pcall(function() app:click(button) end)
			t.equal(#app:take_events(), 0)
		end

		app:phone()
		reject("heiko-agent", first.request)
		still_pending()
		app:desktop()
		switch(app, "heiko-agent")
		app:assert_text("one failure")

		local retry = send("heiko-agent")
		t.equal(retry.request == first.request, false)
		t.equal(retry.title, first.title)
		t.equal(retry.target_run, first.target_run)
		reject("heiko-agent", first.request)
		still_pending()
		reject("heiko-agent", retry.request)
		app:assert_hittable(button)

		switch(app, "docbert")
		still_pending()
		if operation == "extract" then
			app:seed_run({ id = "docbert-extracted", title = "B extracted", request = peer.request, project = "docbert" })
			-- Switching away revokes auto-open, while keeping the matching receipt.
			app:assert_route("Workspace")
			app:assert_text("B extracted")
		else
			reject("docbert", peer.request)
			app:assert_hittable(button)
		end
	end)
end
