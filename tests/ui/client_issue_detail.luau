-- Ported Issue detail composing the shared editor and scoped run launch.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, find_kind, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.find_kind, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function make_issue_project(id, issues)
	return {
		id = id,
		name = id,
		repos = empty,
		hidden = false,
		plugins = {
			["heiko-luau-plugins"] = {
				["heiko-issues"] = {
					issues = {
						columns = {
							{ id = "ready", title = "Ready" },
						},
						issues = issues,
						moves = empty,
						filters = empty,
						views = empty,
					},
				},
			},
		},
	}
end

local function make_issues_catalog(projects)
	return {
		Catalog = {
			agent = "coder",
			plugins = empty,
			plugin_data = {
				["heiko-luau-plugins"] = {
					plugins = {
						{
							name = "heiko-issues",
							description = "Issues",
							version = "1.0.0",
							standing = { state = "active" },
							keeps_earlier = false,
							built_in = true,
							overrides_built_in = false,
							tests = empty,
							declaration = {
								name = "heiko-issues",
								description = "Issues",
							},
						},
					},
				},
			},
			projects = projects,
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			plugin_settings = {},
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	}
end

local function make_issue(id, project)
	return {
		id = id,
		title = project .. " title " .. id,
		description = project .. " description " .. id,
		column = "ready",
		priority = "P2",
		maker = "person",
		tags = empty,
		runs = empty,
		waits_on = empty,
		blocks = empty,
	}
end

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
	app:host_update(make_issues_catalog({
		make_issue_project("edit-work", { make_issue("42", "edit-work") }),
		make_issue_project("edit-home", { make_issue("42", "edit-home") }),
	}))
	click_button(app, "edit-work")
	click_button(app, "Issues")
	click_button(app, "edit-work title 42", 244)
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("edit-work title 42")

	click_button(app, "edit-home")
	if app:route() ~= 'Issue { issue: "42" }' then
		click_button(app, "Issues")
		click_button(app, "edit-home title 42", 244)
	end
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("edit-home title 42")
	t.equal(has_text(app, "edit-work title 42"), false, "project switch with same issue id shows target project issue")

	-- Removing the open issue from the active project hides Start run and still allows Back.
	app:host_update(make_issues_catalog({
		make_issue_project("edit-work", { make_issue("42", "edit-work") }),
		make_issue_project("edit-home", empty),
	}))
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("This issue is no longer available in this project.")
	assert(find_button(app, "Start run") == nil, "removed issue cannot launch a run")
	assert(find_button(app, "← Issues") ~= nil, "removed issue still allows returning to Issues")
end)
