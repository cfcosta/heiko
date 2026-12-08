-- Interactive workflow tests for Issues, Pull Requests, Inbox triage,
-- Ask/Goal states, and Land/Compare/Plan screens.
local heiko = require("heiko")
local t = heiko.test

t.screen("issues sidebar, board, list, and detail navigation work cleanly", function(app)
	app:desktop()
	app:open("inbox")

	-- Open Issues from the sidebar.
	app:click("nav-issues")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:assert_visible("issue-is-14cd")
	app:assert_layout_clean()

	-- Click an issue to open its detail view and verify its content.
	app:click("issue-is-14cd")
	app:assert_route('Issue { issue: "is-14cd" }')
	app:assert_text("is-14cd")
	app:assert_layout_clean()

	-- Return to Issues list view and open another issue.
	app:open("issues-list")
	app:assert_visible("issue-is-6414")
	app:assert_layout_clean()

	app:click("issue-is-6414")
	app:assert_route('Issue { issue: "is-6414" }')
	app:assert_text("is-6414")
	app:assert_layout_clean()

	-- Navigate back to Issues via sidebar and verify clean state.
	app:click("nav-issues")
	app:assert_visible("issue-is-14cd")
	app:assert_layout_clean()
end)

t.screen("pull request screens show branch context on desktop and phone", function(app)
	app:desktop()
	app:open("pr")
	app:assert_text("Pull request")
	app:assert_layout_clean()

	app:open("pr-opened")
	app:assert_text("Pull request")
	app:assert_layout_clean()

	app:open("inbox-pr")
	app:assert_layout_clean()

	-- Verify PR screens at phone width too.
	app:phone()
	app:open("pr")
	app:assert_text("Pull request")
	app:assert_layout_clean()

	app:open("pr-opened")
	app:assert_text("Pull request")
	app:assert_layout_clean()
end)

t.screen("inbox triage covers waiting variants, done tab, and opening runs", function(app)
	app:desktop()
	local inbox_screens = {
		"inbox",
		"inbox-ask",
		"inbox-stopped",
		"inbox-land",
		"inbox-move",
		"inbox-pr",
		"inbox-issues",
		"inbox-rule",
		"inbox-server",
		"inbox-done",
	}
	for _, name in ipairs(inbox_screens) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- Switch between Waiting and Done tabs interactively.
	app:open("inbox")
	app:click("inbox-tab-done")
	app:assert_route("Inbox { done: true, item: None }")
	app:assert_layout_clean()

	app:click("inbox-tab-waiting")
	app:assert_route("Inbox { done: false, item: None }")
	app:assert_layout_clean()

	-- Narrow desktop width (720x600) keeps Inbox preview header inside bounds.
	app:resize(720, 600)
	app:open("inbox")
	app:assert_visible("inbox-open-run")
	app:assert_layout_clean()

	-- Open a run from Inbox, then return via New run.
	app:desktop()
	app:open("inbox-ask")
	app:assert_visible("inbox-open-run")
	app:click("inbox-open-run")
	app:assert_layout_clean()
end)

t.screen("ask, goal, land, compare, and plan screens render cleanly", function(app)
	app:desktop()
	local screens = {
		"ask",
		"ask-note",
		"ask-review",
		"goal",
		"goal-met",
		"goal-stopped",
		"land",
		"land-repositories",
		"compare",
		"plan",
	}
	for _, name in ipairs(screens) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- Verify Compare shows Main and Fork sections clearly.
	app:open("compare")
	app:assert_text("Main")
	app:assert_text("Fork")
	app:assert_layout_clean()

	-- Verify Plan screen header and clean layout.
	app:open("plan")
	app:assert_text("Plan")
	app:assert_layout_clean()
end)
