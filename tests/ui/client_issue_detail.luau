-- Ported Issue detail composing the shared editor and scoped run launch.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, find_kind, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.find_kind, ui.has_text, ui.assert_default_root

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_issue_detail " .. mode .. " opens B, follows dep to A, returns and launches scoped run once",
		function(app)
			app[mode](app)
			app:open("client-inbox")
			app:open("issues-board")
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil
			click_button(app, "List", min_x)
			app:assert_route("Issues { view: List, column: None, filters: {} }")

			-- Open issue B (is-4e99: "Document the header's log line", waits_on is-ced7).
			click_button(app, "Document the header's log line", min_x)
			require_client_root(app, 'Issue { issue: "is-4e99" }')
			app:assert_text("Document the header's log line")
			app:assert_text("Blocked by")
			app:assert_layout_clean()

			-- Follow dependency to A (is-ced7: "Log malformed headers once per run").
			app:take_events()
			click_button(app, "Log malformed headers once per run", min_x)
			require_client_root(app, 'Issue { issue: "is-ced7" }')
			app:assert_text("Log malformed headers once per run")
			app:assert_text("Blocks")
			t.equal(#app:take_events(), 0, "following dependency emits no stray workspace events")
			app:assert_layout_clean()

			-- Return to B via Blocks link and launch scoped run once.
			click_button(app, "Document the header's log line", min_x)
			require_client_root(app, 'Issue { issue: "is-4e99" }')
			app:take_events()

			local start_btn = click_button(app, "Start run", min_x)
			app:assert_text("Starting")
			-- Clicking the same position while pending emits no duplicate launch.
			app:click_xy(start_btn.x + start_btn.w / 2, start_btn.y + start_btn.h / 2)

			local new_runs = ui.events(app, "NewRun")
			t.equal(#new_runs, 1, "launching from issue detail emits exactly one NewRun")
			local launch = new_runs[1]
			t.equal(launch.project, "heiko-agent")
			t.equal(launch.issue, "is-4e99")
			t.equal(launch.prompt, "Document the header's log line")
			t.equal(type(launch.request), "string")

			-- Failure shows error and Retry start; retrying reuses the exact request.
			app:host_update({ LaunchFailed = { request = launch.request, error = "Agent unavailable" } })
			app:assert_text("Agent unavailable")
			click_button(app, "Retry start", min_x)
			local retries = ui.events(app, "NewRun")
			t.equal(#retries, 1, "retrying emits one correlated NewRun")
			t.equal(retries[1].request, launch.request)
			t.equal(retries[1].issue, "is-4e99")

			-- Back returns to the originating Issues List route.
			click_button(app, "← Issues", min_x)
			require_client_root(app, "Issues { view: List, column: None, filters: {} }")
			app:assert_layout_clean()
		end
	)
end

t.screen("client_issue_detail keeps shared edit session alive in second layout", function(app)
	app:issue_form("init")
	app:issue_form("go", { project = "edit-work", issue = "42" })
	require_client_root(app, 'Issue { issue: "42" }')

	-- Open shared editor from Issue detail triage bar, edit title, then switch to second layout.
	click_button(app, "Edit", 244)
	assert(app:issue_form("refresh"))
	require_client_root(app)

	local title = app:issue_form("field", { label = "Title" })
	app:click(title)
	for _ = 1, #"edit-work title 42" do
		app:key("right")
	end
	app:type(" edited")
	assert(find_kind(app, "textbox", "edit-work title 42 edited") ~= nil, "draft updated in default layout")

	app:issue_form("layout", { name = "sheet" })
	click_button(app, "Open issue sheet")
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "client-issue-sheet")
	t.equal(root.body_adapter, false)
	assert(find_kind(app, "textbox", "edit-work title 42 edited") ~= nil, "shared edit draft survives switch to sheet layout")

	click_button(app, "Save from sheet")
	local requests = app:issue_form("take")
	t.equal(#requests, 1)
	assert(app:issue_form("apply", { id = requests[1].id }).status == "applied")
	assert(app:issue_form("reply", { id = requests[1].id }))
	assert(app:issue_form("refresh"))
	local stored = app:issue_form("stored", { project = "edit-work", issue = "42" })
	t.equal(stored.title, "edit-work title 42 edited")
end)

t.screen("client_issue_detail rejects removed issue, project switch with same id, late A result, and preserves draft on failed launch", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("issues-board")
	require_client_root(app)

	-- Open A (is-ced7) and start a run.
	click_button(app, "Log malformed headers once per run", 244)
	require_client_root(app, 'Issue { issue: "is-ced7" }')
	app:take_events()
	click_button(app, "Start run", 244)
	local a_runs = ui.events(app, "NewRun")
	t.equal(#a_runs, 1)
	local a_request = a_runs[1].request

	-- Navigate to B (is-4e99) via Blocks link; late failure for A must not pollute B.
	click_button(app, "Document the header's log line", 244)
	require_client_root(app, 'Issue { issue: "is-4e99" }')
	app:host_update({ LaunchFailed = { request = a_request, error = "Late A failure" } })
	t.equal(has_text(app, "Late A failure", 244), false, "late failure from A does not show on B")
	assert(find_button(app, "Start run", 244) ~= nil, "B Start run stays enabled after late A failure")

	-- Launch B and fail it; error shows on B and Retry start is offered.
	app:take_events()
	click_button(app, "Start run", 244)
	local b_runs = ui.events(app, "NewRun")
	t.equal(#b_runs, 1)
	app:host_update({ LaunchFailed = { request = b_runs[1].request, error = "B launch failed" } })
	app:assert_text("B launch failed")
	assert(find_button(app, "Retry start", 244) ~= nil, "failed launch offers Retry start")

	-- Issue detail in edit-work vs edit-home with identical issue id "42" isolates projects.
	app:issue_form("init")
	app:issue_form("go", { project = "edit-work", issue = "42" })
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("edit-work title 42")

	app:issue_form("go", { project = "edit-home", issue = "42" })
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("edit-home title 42")
	t.equal(has_text(app, "edit-work title 42"), false, "project switch with same issue id shows target project issue")

	-- Navigating to a removed/missing issue hides Start run and still allows Back.
	app:issue_form("go", { project = "edit-home", issue = "missing-999" })
	require_client_root(app, 'Issue { issue: "missing-999" }')
	app:assert_text("This issue is no longer available in this project.")
	assert(find_button(app, "Start run") == nil, "removed issue cannot launch a run")
	assert(find_button(app, "← Issues") ~= nil, "removed issue still allows returning to Issues")
end)
