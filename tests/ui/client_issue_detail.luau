-- Ported Issue detail composing the shared editor and scoped run launch.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local find_button, click_button, find_kind, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.find_kind, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local function make_issue_owner(name, issues)
	return {
		id = fixtures.scope(name),
		name = name,
		data = {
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
	}
end

local function make_issues_catalog(owners)
	return fixtures.catalog({
		plugin_data = {
			["heiko-luau-plugins"] = {
				plugins = {
					{
						name = "heiko-issues",
						description = "Issues",
						version = "1.0.0",
						state = fixtures.active_package("heiko-issues", {source = "built_in", overridden = false}),
						tests = empty,

					},
				},
			},
		},
		owners = fixtures.owners(owners),
	})
end

local function make_issue(id, owner)
	return {
		id = id,
		title = owner .. " title " .. id,
		description = owner .. " description " .. id,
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
			t.equal(launch.owner, nil, "a personal request cannot supply an agent identity")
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

t.screen("client_issue_detail rejects removed issue, owner switch with same id, late A result, and preserves draft on failed launch", function(app)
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

	-- Issue detail in alpha vs beta with identical issue id "42" isolates owners.
	app:host_update(make_issues_catalog({
		make_issue_owner("alpha", { make_issue("42", "alpha") }),
		make_issue_owner("beta", { make_issue("42", "beta") }),
	}))
	click_button(app, "alpha")
	click_button(app, "Issues")
	click_button(app, "alpha title 42", 244)
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("alpha title 42")

	click_button(app, "beta")
	if app:route() ~= 'Issue { issue: "42" }' then
		click_button(app, "Issues")
		click_button(app, "beta title 42", 244)
	end
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("beta title 42")
	t.equal(has_text(app, "alpha title 42"), false, "owner switch with same issue id shows target local issue")

	assert(find_button(app, "Ask agent", 244) ~= nil, "the current agent can be asked about this issue")
	-- Removing the open issue hides setup and still allows Back.
	app:host_update(make_issues_catalog({
		make_issue_owner("alpha", { make_issue("42", "alpha") }),
		make_issue_owner("beta", empty),
	}))
	require_client_root(app, 'Issue { issue: "42" }')
	app:assert_text("This issue is no longer available in this workspace.")
	assert(find_button(app, "Ask agent") == nil, "removed issue cannot be sent")
	assert(find_button(app, "← Issues") ~= nil, "removed issue still allows returning to Issues")
end)

for _, mode in { "desktop", "phone" } do
	t.screen("client_agent_handoffs " .. mode .. " opens only the recipient’s issue", function(app)
		app:desktop()
		app:open("client-inbox")
		local catalog = make_issues_catalog({
			make_issue_owner("alpha", { make_issue("42", "alpha") }),
			make_issue_owner("beta", { make_issue("42", "beta"), make_issue("43", "beta") }),
		})
		local agents = {}
		for _, name in { "alpha", "beta" } do
			table.insert(agents, {
				id = fixtures.actor(name), name = name, purpose = "Build apps",
				status = { state = "waiting" }, triggers = empty,
				used_today = 0, grant = { since = 86400, tokens = 0 }, queued = 0,
			})
		end
		catalog.Catalog.plugin_data["heiko-agents"] = {
			agents = agents,
			handoffs = {
				{
					sender = agents[1].id, recipient = agents[2].id, title = "Export contacts",
					delivery = {
						kind = "assigned", issue = "42",
						answer = { kind = "proposal", summary = "Add a CSV download" },
					},
				},
				{
					sender = agents[1].id, recipient = agents[2].id, title = "Check duplicates",
					delivery = {
						kind = "assigned", issue = "43",
						answer = { kind = "reply", summary = "Two contacts share an email address." },
					},
				},
				{
					sender = agents[1].id, recipient = agents[2].id, title = "Check imports",
					delivery = { kind = "retrying" },
				},
			},
		}
		app:host_update(catalog)
		app:click("alpha")
		app:click("Issues")
		app:click("Handoffs")
		app:assert_text("beta proposed a change")
		app:assert_text("Add a CSV download")
		app:assert_text("beta replied")
		app:assert_text("Two contacts share an email address.")
		app:assert_text("Check imports")
		t.equal(find_button(app, "Open 42"), nil)
		t.equal(find_button(app, "Open 43"), nil)
		app:click("Back to chat")
		app:click("beta")
		app:click("Issues")
		app[mode](app)
		app:click("Handoffs")
		require_client_root(app)
		app:assert_text("Export contacts")
		app:assert_text("Add a CSV download")
		app:assert_text("beta replied")
		app:assert_text("Two contacts share an email address.")
		assert(find_button(app, "Open 43") ~= nil, "a reply keeps its issue available")
		t.equal(has_text(app, "Check imports"), false)
		app:assert_layout_clean()
		app:click("Open 42")
		require_client_root(app, 'Issue { issue: "42" }')
		app:assert_text("beta title 42")
	end)

	t.screen("client_agent_handoffs " .. mode .. " renders when issues board is unavailable", function(app)
		app:desktop()
		app:open("client-inbox")
		local alpha_id = fixtures.actor("alpha")
		local beta_id = fixtures.actor("beta")
		local catalog = fixtures.catalog({
			owners = fixtures.owners({
				{ id = fixtures.scope("alpha"), name = "alpha" },
				{ id = fixtures.scope("beta"), name = "beta" },
			}),
			plugin_data = {
				["heiko-agents"] = {
					agents = {
						{
							id = alpha_id, name = "alpha", purpose = "Coordinate",
							status = { state = "waiting" }, triggers = empty,
							used_today = 0, grant = { since = 86400, tokens = 0 }, queued = 0,
						},
						{
							id = beta_id, name = "beta", purpose = "Build",
							status = { state = "waiting" }, triggers = empty,
							used_today = 0, grant = { since = 86400, tokens = 0 }, queued = 0,
						},
					},
					handoffs = {
						{
							sender = alpha_id, recipient = beta_id, title = "Coordinate sprint",
							delivery = {
								kind = "assigned", issue = "is-6f6c",
								answer = { kind = "reply", summary = string.rep("Progress update. ", 40) },
							},
						},
					},
				},
			},
		})
		app:host_update(catalog)
		app:click("alpha")
		app:click("Issues")
		app[mode](app)
		app:click("Handoffs")
		require_client_root(app)
		app:assert_text("Coordinate sprint")
		app:assert_text("beta replied")
		app:assert_layout_clean()
	end)
end

for _, mode in { "desktop", "phone" } do
	t.screen("client_inbox_review " .. mode .. " opens the proposed checkout without answering", function(app)
		app:desktop()
		app:open("client-inbox")
		app:host_update({ History = empty })
		local issue = make_issue("is-1", "beta")
		issue.column = "in_progress"
		issue.runs = { "work" }
		local beta = make_issue_owner("beta", { issue })
		local move = {
			id = "mv-1", issue = issue.id, run = "work", to = "in_review",
			title = "Ready for review", line = "Updated the report",
			confirm = { label = "Move to In review", action = "confirm", args = { move = "mv-1" } },
			refuse = { label = "Leave in In progress", action = "refuse", args = { move = "mv-1" } },
		}
		beta.data["heiko-issues"].issues.moves = { move }
		local function publish()
			app:host_update(make_issues_catalog({ beta }))
		end
		publish()
		local run = fixtures.live_run("work", beta.id)
		run.issue = issue.id
		run.checkout = "api"
		app:host_update({ Run = run })
		click_button(app, "beta")
		if mode == "phone" then app:phone() end
		click_button(app, "Inbox")
		app:assert_text("Ready for review")
		t.equal(find_button(app, "Review"), nil, "the checkout is still running")

		move.to = "done"
		publish()
		run.status = { Finished = "Stop" }
		app:host_update({ Run = run })
		t.equal(find_button(app, "Review"), nil, "a different proposal has no review shortcut")
		move.to = "in_review"
		issue.runs = { "other" }
		publish()
		t.equal(find_button(app, "Review"), nil, "the issue must still own this run")
		issue.runs = { "work" }
		publish()
		app:assert_text("Move to In review")
		app:assert_text("Leave in In progress")
		if mode == "phone" then
			click_button(app, "Ready for review")
			app:assert_text("Open the run")
			app:assert_hittable("Review")
			move.to = "done"
			publish()
			t.equal(find_button(app, "Review"), nil, "a stale preview can't review another proposal")
			move.to = "in_review"
			publish()
		end
		app:assert_layout_clean()
		app:take_events()
		click_button(app, "Review")
		app:assert_route('PullRequest(RunId("work"))')
		t.equal(#app:take_events(), 0, "navigation neither answers the proposal nor prepares a draft")
	end)
end
