local t = require("heiko").test

local function selectFile(app)
	app:assert_hittable("ws-combined-file-2")
	app:click("ws-combined-file-2")
	return app:take_events()
end

local function answer(app, request, outcome)
	local response = {
		project = request.project, repo = request.repo, path = request.path,
		diff_key = request.diff_key,
	}
	if outcome == "ok" then
		local lines = {}
		for n = 1, 42 do
			table.insert(lines, { kind = "Added", new = n, text = "accepted line " .. n })
		end
		response.diff = {
			path = request.path, kind = "added", added = 42, removed = 0, binary = false,
			hunks = { { header = "@@ -0,0 +1,42 @@", lines = lines } },
		}
	elseif outcome == "error" then
		response.error = "earlier read failed"
	end
	app:host_update({ ProjectWorkspaceFileDiff = response })
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, late in ipairs({ "error", "unavailable" }) do
		t.screen("#164 " .. mode .. " a late " .. late .. " cannot evict the current diff", function(app)
			app[mode](app)
			app:open("workspace-clean")
			app:assert_hittable("ws-combined-file-0")
			app:click("ws-combined-file-0")
			app:take_events()
			local first = selectFile(app)[1].LoadProjectWorkspaceFileDiff
			t.equal(first.path, "crates/heiko-ai/tests/retry_after.rs")
			app:assert_visible("ws-combined-diff-loading")
			t.equal(#selectFile(app), 0)
			t.equal(#selectFile(app), 0, "reopening while a read is pending coalesces")
			answer(app, first, "ok")
			app:assert_text("accepted line 1")
			answer(app, first, late)
			app:assert_text("accepted line 1")
		end)
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#164 " .. mode .. " can retry a genuine failed diff", function(app)
		app[mode](app)
		app:open("workspace-clean")
		app:click("ws-combined-file-0")
		app:take_events()
		local first = selectFile(app)[1].LoadProjectWorkspaceFileDiff
		answer(app, first, "error")
		app:assert_visible("ws-combined-diff-failed")
		app:assert_hittable("ws-combined-diff-retry")
		app:click("ws-combined-diff-retry")
		local retry = app:take_events()[1].LoadProjectWorkspaceFileDiff
		t.equal(retry, first)
		app:assert_visible("ws-combined-diff-loading")
		local stale = table.clone(first)
		stale.diff_key = { "old-trunk", "old-merge" }
		answer(app, stale, "unavailable")
		app:assert_visible("ws-combined-diff-loading")
		answer(app, retry, "ok")
		app:assert_text("accepted line 1")
		t.equal(#selectFile(app), 0)
		t.equal(#selectFile(app), 0, "reopening reuses the loaded diff")
		app:assert_text("accepted line 1")
	end)
end
