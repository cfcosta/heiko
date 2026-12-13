-- Ported combined diff filters, selection by repository and path, retry, and
-- native diff mounting on desktop and phone.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local PROJECT = "heiko-agent"

local function multi_repo_snapshot(revision)
	return {
		ProjectWorkspace = {
			project = PROJECT,
			revision = revision,
			repo_names = { "api", "web" },
			repo_revisions = {
				api = { "base-api", "merge-api-" .. revision },
				web = { "base-web", "merge-web-" .. revision },
			},
			runs = {
				{
					run = "run-alpha",
					title = "Retry backoff",
					status = "in_progress",
					running = false,
					excluded = false,
					touched_repos = { "api" },
					conflicted = false,
				},
				{
					run = "run-beta",
					title = "Web header",
					status = "in_review",
					running = false,
					excluded = false,
					touched_repos = { "web" },
					conflicted = false,
				},
			},
			combined_files = {
				{
					repo = "api",
					path = "src/lib.rs",
					kind = "modified",
					added = 3,
					removed = 1,
					touched_by = { "run-alpha" },
				},
				{
					repo = "web",
					path = "src/lib.rs",
					kind = "modified",
					added = 2,
					removed = 0,
					touched_by = { "run-beta" },
				},
			},
		},
	}
end

local function make_diff(path, added, removed, marker)
	local lines = {}
	for n = 1, added do
		table.insert(lines, { kind = "Added", new = n, text = marker .. " line " .. n })
	end
	if removed > 0 then
		table.insert(lines, 1, { kind = "Removed", old = 1, text = marker .. " old" })
	end
	return {
		path = path,
		kind = "modified",
		added = added,
		removed = removed,
		binary = false,
		hunks = {
			{
				header = string.format("@@ -1,%d +1,%d @@", removed, added),
				lines = lines,
			},
		},
	}
end

local function open_client_workspace(app, mode, revision)
	app[mode](app)
	app:open("client-inbox")
	app:open("workspace-clean")
	app:take_events()
	require_client_root(app)
	app:host_update(multi_repo_snapshot(revision or 200))
	app:take_events()
	app:assert_route("Workspace")
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_workspace_diff "
			.. mode
			.. " selects same path across repos, filters, reorders responses, retries failure, and clears filters",
		function(app)
			open_client_workspace(app, mode, 200)
			local min_x = mode == "desktop" and 244 or nil
			app:assert_layout_clean()
			ui.quiet(app)

			-- Select api/src/lib.rs first.
			click_button(app, "api/src/lib.rs", min_x)
			local api_events = app:take_events()
			t.equal(#api_events, 1, "selecting api/src/lib.rs emits one diff load")
			local api_req = api_events[1].LoadProjectWorkspaceFileDiff
			assert(api_req ~= nil, "expected LoadProjectWorkspaceFileDiff for api")
			t.equal(api_req.repo, "api")
			t.equal(api_req.path, "src/lib.rs")

			-- Before api replies, switch selection to web/src/lib.rs (same path, different repo).
			click_button(app, "web/src/lib.rs", min_x)
			local web_events = app:take_events()
			t.equal(#web_events, 1, "selecting web/src/lib.rs emits one diff load")
			local web_req = web_events[1].LoadProjectWorkspaceFileDiff
			assert(web_req ~= nil, "expected LoadProjectWorkspaceFileDiff for web")
			t.equal(web_req.repo, "web")
			t.equal(web_req.path, "src/lib.rs")

			-- Deliver api response out of order while web is selected: web stays loading.
			app:host_update({
				ProjectWorkspaceFileDiff = {
					project = PROJECT,
					repo = api_req.repo,
					path = api_req.path,
					diff_key = api_req.diff_key,
					diff = make_diff("src/lib.rs", 3, 1, "api-patch"),
				},
			})
			t.equal(has_text(app, "Loading diff…", min_x), true, "web stays loading when api arrives")
			ui.assert_not_text(app, "api-patch line 1", "api diff must not show under web selection")

			-- Fail web diff, then retry and succeed.
			app:host_update({
				ProjectWorkspaceFileDiff = {
					project = PROJECT,
					repo = web_req.repo,
					path = web_req.path,
					diff_key = web_req.diff_key,
					error = "temporary io error",
				},
			})
			t.equal(has_text(app, "Could not load diff: temporary io error", min_x), true)
			app:assert_layout_clean()

			click_button(app, "Retry", min_x)
			local retry_events = app:take_events()
			t.equal(#retry_events, 1, "retry emits one diff load")
			t.equal(retry_events[1].LoadProjectWorkspaceFileDiff, web_req)

			app:host_update({
				ProjectWorkspaceFileDiff = {
					project = PROJECT,
					repo = web_req.repo,
					path = web_req.path,
					diff_key = web_req.diff_key,
					diff = make_diff("src/lib.rs", 2, 0, "web-patch"),
				},
			})
			app:assert_text("web-patch line 1")
			app:assert_layout_clean()

			-- Filter by repo=api and run=Web header -> zero matches -> Clear filters restores both.
			click_button(app, "api", min_x)
			ui.quiet(app)
			click_button(app, "Filter by run Web header", min_x)
			ui.quiet(app)
			t.equal(has_text(app, "No files match the current filter.", min_x), true)
			app:assert_layout_clean()

			click_button(app, "Clear filters", min_x)
			ui.quiet(app)
			assert(find_button(app, "api/src/lib.rs", min_x) ~= nil, "api/src/lib.rs restored")
			assert(find_button(app, "web/src/lib.rs", min_x) ~= nil, "web/src/lib.rs restored")
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_workspace_diff rejects late stale response, hidden selection press, and distinguishes unavailable from empty patch",
	function(app)
		open_client_workspace(app, "desktop", 300)
		local min_x = 244

		-- Select web/src/lib.rs and verify stale diff_key response is ignored.
		click_button(app, "web/src/lib.rs", min_x)
		local req = app:take_events()[1].LoadProjectWorkspaceFileDiff
		assert(req ~= nil)

		app:host_update({
			ProjectWorkspaceFileDiff = {
				project = PROJECT,
				repo = req.repo,
				path = req.path,
				diff_key = { "stale-base", "stale-merge" },
				diff = make_diff("src/lib.rs", 2, 0, "stale-patch"),
			},
		})
		t.equal(has_text(app, "Loading diff…", min_x), true, "stale diff_key reply is ignored")
		ui.assert_not_text(app, "stale-patch line 1")

		-- Unavailable response renders distinct unavailable copy + Retry (never empty patch).
		app:host_update({
			ProjectWorkspaceFileDiff = {
				project = PROJECT,
				repo = req.repo,
				path = req.path,
				diff_key = req.diff_key,
			},
		})
		t.equal(has_text(app, "Diff preview is unavailable for this file.", min_x), true)
		assert(find_button(app, "Retry", min_x) ~= nil, "unavailable state exposes Retry")

		-- Filter to api so web/src/lib.rs is hidden; pressing the old id must not succeed or emit events.
		local web_btn = assert(find_button(app, "web/src/lib.rs", min_x))
		click_button(app, "api", min_x)
		ui.quiet(app)
		assert(find_button(app, "web/src/lib.rs", min_x) == nil, "web row is hidden under api filter")
		ui.assert_not_hittable(app, web_btn.id, "hidden row cannot be clicked")
		ui.quiet(app)
		app:assert_layout_clean()
	end
)

t.screen("client_workspace_diff preserves legacy native root opt-in boundary", function(app)
	app:desktop()
	app:open("workspace-clean")
	t.equal(app:root().kind, "native", "legacy workspace screen stays on native root without opt-in")
end)
