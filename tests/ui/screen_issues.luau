-- Interactive screen tests for Issues board/list, proposed moves, and Issue detail.
local heiko = require("heiko")
local t = heiko.test

t.screen("issues board groups by column and switches to the list and back", function(app)
	app:desktop()
	app:open("issues-board")
	app:take_events()

	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:assert_visible("issues-view-board")
	app:assert_visible("issues-view-list")
	app:assert_text("Ready")
	app:assert_text("In progress")
	app:assert_text("In review")
	app:assert_text("Blocked")
	app:assert_visible("issue-is-14cd")
	app:assert_visible("issue-is-3f2a")
	app:assert_layout_clean()

	-- Toggle from Board to List view.
	app:click("issues-view-list")
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	app:assert_visible("issue-is-14cd")
	app:assert_visible("issue-is-3f2a")
	app:assert_text("Ready")
	app:assert_text("In progress")
	app:assert_layout_clean()

	-- Toggle back to Board view and verify narrow 720px layout has no overflow.
	app:click("issues-view-board")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:resize(720, 600)
	app:assert_visible("issues-view-board")
	app:assert_visible("issue-is-14cd")
	app:assert_layout_clean()
end)

t.screen("a proposed issue move emits the selected Confirm or Refuse action", function(app)
	app:desktop()
	for _, decision in ipairs({ "confirm", "refuse" }) do
		app:open("issues-proposed")
		app:take_events()
		local selector = "move-" .. decision .. "-mv-1"
		app:assert_hittable(selector)
		app:click(selector)

		local matched = false
		for _, event in ipairs(app:take_events()) do
			local act = type(event) == "table" and event.PluginAct or nil
			local action = act and act.action
			if act and act.plugin == "heiko-luau-plugins" and action.act == "project_action"
				and action.plugin == "heiko-issues" and action.action == decision and action.args.move == "mv-1" then
				matched = true
			end
		end
		t.equal(matched, true, decision .. " emits the exact action for the seeded move")
	end
end)

t.screen("issue detail starts a run carrying the issue id and navigates back", function(app)
	app:desktop()
	app:open("issues-board")

	-- Open an issue with a full description and column metadata.
	app:click("issue-is-3f2a")
	app:assert_route('Issue { issue: "is-3f2a" }')
	app:assert_text("Honor Retry-After on 429 and 503")
	app:assert_text("is-3f2a")
	app:assert_text("In progress")
	app:assert_text("Servers send Retry-After on 429 and 503")
	app:assert_visible("issue-start-run")
	app:assert_visible("issue-back-btn")
	app:assert_layout_clean()

	-- Start run emits WorkspaceEvent::NewRun carrying the issue id and title.
	app:take_events()
	app:click("issue-start-run")
	local events = app:take_events()
	local started = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			started = ev.NewRun
		end
	end
	t.equal(started ~= nil, true, "clicking Start run emits WorkspaceEvent::NewRun")
	t.equal(started.issue, "is-3f2a", "NewRun carries the issue id")
	t.equal(started.prompt, "Honor Retry-After on 429 and 503", "NewRun carries the issue title")

	-- Back to issues returns to the Issues board.
	app:click("issue-back-btn")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:assert_visible("issue-is-14cd")
	app:assert_layout_clean()
end)

t.screen("issues board, list, and detail stay layout-clean at phone width", function(app)
	app:phone()
	app:open("issues-board")
	app:assert_visible("issues-view-board")
	app:assert_visible("issues-view-list")
	app:assert_visible("issue-is-14cd")
	app:assert_layout_clean()

	app:click("issues-view-list")
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	app:assert_visible("issue-is-3f2a")
	app:assert_layout_clean()

	app:click("issue-is-3f2a")
	app:assert_route('Issue { issue: "is-3f2a" }')
	app:assert_visible("issue-start-run")
	app:assert_visible("issue-back-btn")
	app:assert_layout_clean()

	app:click("issue-back-btn")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:assert_layout_clean()
end)

t.screen("issues list and board open an issue detail screen on click", function(app)
	app:desktop()
	app:open("issues-list")
	app:assert_layout_clean()

	local first_issue = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "issue-" then
			first_issue = el
			break
		end
	end
	t.equal(first_issue ~= nil, true, "the board has a selectable issue")
	do
		local issue_id = string.sub(first_issue.id, 7)
		app:click(first_issue.id)
		t.equal(
			app:route(),
			'Issue { issue: "' .. issue_id .. '" }',
			"clicking an issue opens its detail route"
		)
		app:assert_layout_clean()
	end
end)
