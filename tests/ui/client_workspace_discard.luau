-- Scoped Luau workspace discard prompt and trusted native confirmation (#353).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local project = "heiko-agent"

local function open_client_dirty(app, mode)
	app[mode](app)
	app:open("client-inbox")
	app:open("workspace-dirty")
	app:take_events()
	require_client_root(app, "Workspace")
end

local function multi_repo_update(revision, api_wc, files)
	local dirty_files = files
		or {
			{ repo = "api", path = "src/retry.rs", kind = "modified", added = 8, removed = 2 },
			{ repo = "web", path = "src/app.ts", kind = "added", added = 12, removed = 0 },
		}
	local added = 0
	local removed = 0
	for _, f in ipairs(dirty_files) do
		added = added + f.added
		removed = removed + f.removed
	end
	return {
		ProjectWorkspace = {
			project = project,
			revision = revision,
			repo_names = { "api", "web" },
			dirty_files = dirty_files,
			dirty_added = added,
			dirty_removed = removed,
			user_commits_above_megamerge = 1,
			repo_edit_identities = {
				api = {
					megamerge_commit_id = "mm-api-1",
					wc_commit_id = api_wc or "wc-api-1",
					user_commits_above_megamerge = 1,
				},
				web = {
					megamerge_commit_id = "mm-web-1",
					wc_commit_id = "wc-web-1",
					user_commits_above_megamerge = 0,
				},
			},
		},
	}
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_workspace_discard " .. mode .. " offers, cancels, reopens, and confirms multi-repo discard with exact scope",
		function(app)
			open_client_dirty(app, mode)
			local min_x = mode == "desktop" and 244 or nil
			app:host_update(multi_repo_update(20, "wc-api-1"))
			app:assert_layout_clean()
			ui.quiet(app)

			-- Open discard prompt -> zero events, reviewed scope and trusted confirm button visible.
			click_button(app, "Discard", min_x)
			ui.quiet(app)
			t.equal(
				has_text(app, "Discard 2 files across 2 repositories and 1 saved change?", min_x),
				true,
				"multi-repo discard prompt shown"
			)
			assert(find_button(app, "Confirm discard", min_x) ~= nil, "confirm discard button visible")

			-- Cancel -> zero events, confirm prompt dismissed.
			click_button(app, "Cancel discard", min_x)
			ui.quiet(app)
			t.equal(find_button(app, "Confirm discard", min_x), nil, "confirm button removed after cancel")

			-- Reopen and explicitly confirm.
			click_button(app, "Discard", min_x)
			ui.quiet(app)
			assert(find_button(app, "Confirm discard", min_x) ~= nil, "confirm discard button visible on reopen")
			click_button(app, "Confirm discard", min_x)

			local events = app:take_events()
			t.equal(#events, 1, "confirm emits exactly one DiscardWorkspaceEdits event")
			local ev = events[1].DiscardWorkspaceEdits
			assert(ev ~= nil, "expected DiscardWorkspaceEdits")
			t.equal(ev.project, project)
			t.equal(ev.expected.user_commits_above_megamerge, 1)
			t.equal(ev.expected.repo_identities.api.wc_commit_id, "wc-api-1")
			t.equal(ev.expected.repo_identities.web.wc_commit_id, "wc-web-1")
			t.equal(ev.expected.dirty_files, {
				{ "api", "src/retry.rs", "modified", 8, 2 },
				{ "web", "src/app.ts", "added", 12, 0 },
			})
			t.equal(find_button(app, "Confirm discard", min_x), nil, "confirm button clears after dispatch")
			app:assert_layout_clean()
		end
	)
end

t.screen(
	"client_workspace_discard revalidates on added file or changed repo revision and discards nothing on drift",
	function(app)
		open_client_dirty(app, "desktop")
		local min_x = 244
		app:host_update(multi_repo_update(30, "wc-api-1"))
		ui.quiet(app)

		-- Open prompt, then add a file -> prompt clears, revalidation notice appears, zero events.
		click_button(app, "Discard", min_x)
		assert(find_button(app, "Confirm discard", min_x) ~= nil, "confirm discard button visible")
		local expanded_files = {
			{ repo = "api", path = "src/retry.rs", kind = "modified", added = 8, removed = 2 },
			{ repo = "web", path = "src/app.ts", kind = "added", added = 12, removed = 0 },
			{ repo = "web", path = "src/extra.ts", kind = "added", added = 4, removed = 0 },
		}
		app:host_update(multi_repo_update(31, "wc-api-1", expanded_files))
		ui.quiet(app)
		t.equal(find_button(app, "Confirm discard", min_x), nil, "added file invalidates open discard prompt")
		t.equal(
			has_text(app, "Your changes updated — review the latest changes before discarding.", min_x),
			true,
			"revalidation notice shown after added file"
		)

		-- Reopen on rev 31, then mutate api wc_commit_id with same files -> prompt clears, notice shown.
		click_button(app, "Discard", min_x)
		assert(find_button(app, "Confirm discard", min_x) ~= nil, "confirm discard button visible on rev 31")
		app:host_update(multi_repo_update(32, "wc-api-2", expanded_files))
		ui.quiet(app)
		t.equal(find_button(app, "Confirm discard", min_x), nil, "mutated repo revision invalidates open prompt")
		t.equal(
			has_text(app, "Your changes updated — review the latest changes before discarding.", min_x),
			true,
			"revalidation notice shown after repo revision change"
		)

		-- Reopen on rev 32 and confirm -> emits one event bound to rev 32's scope.
		click_button(app, "Discard", min_x)
		assert(find_button(app, "Confirm discard", min_x) ~= nil, "confirm discard button visible on rev 32")
		click_button(app, "Confirm discard", min_x)
		local events = app:take_events()
		t.equal(#events, 1, "revalidated confirm emits one event")
		local ev = events[1].DiscardWorkspaceEdits
		assert(ev ~= nil, "expected DiscardWorkspaceEdits")
		t.equal(ev.expected.repo_identities.api.wc_commit_id, "wc-api-2")
		t.equal(#ev.expected.dirty_files, 3)
		app:assert_layout_clean()
	end
)

t.screen("client_workspace_discard opens directly on bundled client root", function(app)
	app:desktop()
	app:open("workspace-dirty")
	require_client_root(app)
	app:assert_layout_clean()
end)
