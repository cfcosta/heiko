local t = require("heiko").test
local ui = require("ui")

local FILE_0 = "heiko-agent/crates/heiko-ai/src/retry.rs"
local FILE_2 = "heiko-agent/crates/heiko-ai/tests/retry_after.rs"

local function min_x_for(mode)
	return mode == "desktop" and 244 or nil
end

local function selectFile(app, mode)
	ui.click_button(app, FILE_2, min_x_for(mode))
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
			local min_x = min_x_for(mode)
			app[mode](app)
			app:open("workspace-clean")
			ui.click_button(app, FILE_0, min_x)
			app:take_events()
			local first = selectFile(app, mode)[1].LoadProjectWorkspaceFileDiff
			t.equal(first.path, "crates/heiko-ai/tests/retry_after.rs")
			t.equal(ui.has_text(app, "Loading diff…", min_x), true)
			t.equal(#selectFile(app, mode), 0)
			t.equal(#selectFile(app, mode), 0, "reopening while a read is pending coalesces")
			answer(app, first, "ok")
			app:assert_text("accepted line 1")
			answer(app, first, late)
			app:assert_text("accepted line 1")
		end)
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#164 " .. mode .. " can retry a genuine failed diff", function(app)
		local min_x = min_x_for(mode)
		if mode == "phone" then app:resize(390, 960) else app:desktop() end
		app:open("workspace-clean")
		ui.click_button(app, FILE_0, min_x)
		app:take_events()
		local first = selectFile(app, mode)[1].LoadProjectWorkspaceFileDiff
		answer(app, first, "error")
		t.equal(ui.has_text(app, "Could not load diff: earlier read failed", min_x), true)
		ui.click_button(app, "Retry", min_x)
		local retry = app:take_events()[1].LoadProjectWorkspaceFileDiff
		t.equal(retry, first)
		t.equal(ui.has_text(app, "Loading diff…", min_x), true)
		local stale = table.clone(first)
		stale.diff_key = { "old-trunk", "old-merge" }
		answer(app, stale, "unavailable")
		t.equal(ui.has_text(app, "Loading diff…", min_x), true)
		answer(app, retry, "ok")
		app:assert_text("accepted line 1")
		t.equal(#selectFile(app, mode), 0)
		t.equal(#selectFile(app, mode), 0, "reopening reuses the loaded diff")
		app:assert_text("accepted line 1")
	end)
end
