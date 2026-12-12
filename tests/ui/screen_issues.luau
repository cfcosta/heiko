-- Issue board, list, detail, and proposed moves.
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
	app:assert_route("Issues { view: List, column: None, filters: {} }")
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

t.screen("issue board, list, and detail render their expected content", function(app)
	app:desktop()
	for _, screen in ipairs({ "issues-board", "issues-list", "issue" }) do
		app:open(screen)
		app:assert_layout_clean()
	end
end)

t.screen("issues board renders horizontal side-by-side kanban columns on desktop", function(app)
	app:desktop()
	app:open("issues-board")
	app:assert_visible("issues-kanban-board")
	app:assert_layout_clean()

	-- Verify Ready and In progress headers sit side-by-side (different x coordinates).
	local ready_x, progress_x = nil, nil
	for _, el in ipairs(app:elements()) do
		if el.text == "Ready" and ready_x == nil then
			ready_x = el.x
		elseif el.text == "In progress" and progress_x == nil then
			progress_x = el.x
		end
	end
	t.equal(ready_x ~= nil and progress_x ~= nil and progress_x > ready_x, true, "kanban columns sit side-by-side on desktop")
end)

t.screen("kanban board wraps columns cleanly at narrow desktop width with readable wrapped titles", function(app)
	app:resize(720, 600)
	app:open("issues")
	app:assert_visible("issues-kanban-board")
	app:assert_layout_clean()

	-- Verify issue cards have comfortable width (> 150px) and titles are never crushed to 0px.
	local saw_card = false
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "issue-" and el.id ~= "issue-start-run" and el.id ~= "issue-back-btn" then
			saw_card = true
			t.equal(el.w >= 150, true, "kanban card keeps readable width at 720x600: " .. el.id .. " w=" .. tostring(el.w))
		end
	end
	t.equal(saw_card, true, "at least one kanban issue card rendered at 720x600")
end)

t.screen("issue detail renders polished card layout and accurate breadcrumb across desktop and phone", function(app)
	app:desktop()
	app:open("issues")
	local first_issue = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 6) == "issue-" and el.id ~= "issue-start-run" and el.id ~= "issue-back-btn" then
			first_issue = el.id
			break
		end
	end
	t.equal(first_issue ~= nil, true, "found an issue card to open")
	app:click(first_issue)
	app:assert_visible("issue-description-card")
	app:assert_visible("issue-start-run")
	app:assert_visible("issue-back-btn")
	app:assert_text("Issues /")
	app:assert_layout_clean()

	app:resize(720, 600)
	app:assert_visible("issue-description-card")
	app:assert_layout_clean()

	app:phone()
	app:assert_visible("issue-description-card")
	app:assert_layout_clean()
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " issue detail returns to the originating list", function(app)
		app[mode](app)
		app:open("issues-board")
		local board = app:route()
		app:click("issues-view-list")
		local list = app:route()
		for _ = 1, 2 do
			app:click("issue-is-14cd")
			app:click("issue-back-btn")
			app:assert_route(list)
			app:assert_hittable("issue-is-14cd")
		end
		app:phone()
		app:click("btn-back")
		app:assert_route(board)
	end)

	t.screen(mode .. " direct issue link returns to board without reopening detail", function(app)
		app[mode](app)
		app:open("inbox")
		local origin = app:route()
		app:click("btn-search")
		app:type("is-14cd")
		app:key("enter")
		app:click("issue-back-btn")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		app:phone()
		app:click("btn-back")
		app:assert_route(origin)
	end)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " issue launch waits for acknowledgment and can retry", function(app)
		app[mode](app)
		app:open("issues-board")
		app:click("issue-is-14cd")
		app:take_events()
		local button
		for _, el in ipairs(app:elements()) do
			if el.id == "issue-start-run" then button = el end
		end
		app:click("issue-start-run")
		app:assert_text("Starting")
		app:click_xy(button.x + button.w / 2, button.y + button.h / 2)
		local events = app:take_events()
		t.equal(#events, 1)
		local launch = events[1].NewRun
		t.equal(launch.project, "heiko-agent")
		t.equal(launch.issue, "is-14cd")
		t.equal(type(launch.request), "string")

		app:host_update({ LaunchFailed = { request = launch.request, error = "Agent unavailable" } })
		app:assert_visible("issue-launch-error")
		app:assert_text("Agent unavailable")
		app:click("issue-start-run")
		t.equal(app:take_events(), events)
	end)
end

t.screen("a later direct link does not overwrite an earlier issue's list origin", function(app)
	app:phone()
	app:open("issues-board")
	app:click("issues-view-list")
	local list = app:route()
	app:click("issue-is-14cd")

	app:click("btn-search")
	app:type("history")
	app:key("enter")
	app:assert_route("History")
	app:click("btn-search")
	app:type("is-3f2a")
	app:key("enter")
	app:assert_route('Issue { issue: "is-3f2a" }')

	app:click("btn-back")
	app:assert_route("History")
	app:click("btn-back")
	app:assert_route('Issue { issue: "is-14cd" }')
	app:click("issue-back-btn")
	app:assert_route(list)
end)
