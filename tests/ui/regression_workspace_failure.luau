local t = require("heiko").test
local ui = require("ui")
local cases = {
	{
		function(app)
			return ui.find_element(app, function(el)
				return el.kind == "button" and string.sub(el.text, 1, 8) == "Move to "
			end)
		end,
		"MoveWorkspaceToRun",
		"move",
	},
	{
		function(app)
			return ui.find_button(app, "Create run from changes")
		end,
		"StartRunFromWorkspace",
		"extract",
	},
}

local function switch(app, project)
	ui.click_button(app, project)
	ui.click_button(app, "Workspace")
	app:assert_route("Workspace")
end

for _, case in ipairs(cases) do
	local find_action, event, operation = case[1], case[2], case[3]
	t.screen("#153 one rejection cannot release both projects for " .. event, function(app)
		app:desktop()
		app:open("workspace-dirty")
		local function send(project)
			app:take_events()
			local btn = assert(find_action(app), "missing action button for " .. event)
			app:assert_hittable(btn.id)
			app:click(btn.id)
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1][event].project, project)
			t.equal(find_action(app), nil)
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
		if event == "MoveWorkspaceToRun" then ui.click_button(app, "Target B") end
		local peer = send("docbert")
		local function reject(project, request)
			app:host_update({ ProjectWorkspaceRejected = {
				project = project, operation = operation, request = request, error = "one failure",
			} })
		end
		local function still_pending()
			t.equal(find_action(app), nil)
			app:take_events()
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
		local restored = assert(find_action(app), "action button should be restored after rejection")
		app:assert_hittable(restored.id)

		switch(app, "docbert")
		still_pending()
		if operation == "extract" then
			app:seed_run({ id = "docbert-extracted", title = "B extracted", request = peer.request, project = "docbert" })
			-- Switching away revokes auto-open, while keeping the matching receipt.
			app:assert_route("Workspace")
			app:assert_text("B extracted")
		else
			reject("docbert", peer.request)
			local peer_restored = assert(find_action(app), "peer action button should be restored after rejection")
			app:assert_hittable(peer_restored.id)
		end
	end)
end
