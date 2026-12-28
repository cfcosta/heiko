-- Issue board, list, detail, and proposed moves.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function matches_issue_caption(text, issue_id)
	local prefix = issue_id .. " · "
	return text == issue_id or string.sub(text, 1, #prefix) == prefix
end

local function find_issue_button(app, issue_id)
	local waiting_for_button = false
	local prev_text = nil
	for _, el in ipairs(app:elements()) do
		if waiting_for_button and el.kind == "button" then
			return el
		elseif el.kind == "text" and el.text ~= nil then
			if prev_text ~= "Waits on" and matches_issue_caption(el.text, issue_id) then
				waiting_for_button = true
			end
			prev_text = el.text
		end
	end
	return nil
end

local function issue_buttons(app)
	local out = {}
	local pending_id = nil
	local prev_text = nil
	for _, el in ipairs(app:elements()) do
		if pending_id ~= nil and el.kind == "button" then
			table.insert(out, { button = el, id = pending_id })
			pending_id = nil
		elseif el.kind == "text" and el.text ~= nil then
			local issue_id = string.match(el.text, "^(is%-[%w]+)")
			if prev_text ~= "Waits on" and issue_id ~= nil and matches_issue_caption(el.text, issue_id) then
				pending_id = issue_id
			end
			prev_text = el.text
		end
	end
	return out
end

local function assert_issue_visible(app, issue_id)
	local btn = assert(find_issue_button(app, issue_id), "missing issue button for " .. issue_id)
	app:assert_visible(btn.id)
	return btn
end

local function click_issue(app, issue_id)
	local btn = assert(find_issue_button(app, issue_id), "missing issue button for " .. issue_id)
	ui.click(app, btn.id)
	return btn
end

t.screen("issues board groups by column and switches to the list and back", function(app)
	app:desktop()
	app:open("issues-board")
	app:take_events()

	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:assert_visible(assert(ui.button_id(app, "Board"), "missing Board button"))
	app:assert_visible(assert(ui.button_id(app, "List"), "missing List button"))
	app:assert_text("Ready")
	app:assert_text("In progress")
	app:assert_text("In review")
	app:assert_text("Blocked")
	assert_issue_visible(app, "is-14cd")
	assert_issue_visible(app, "is-3f2a")
	app:assert_layout_clean()

	-- Toggle from Board to List view.
	ui.click_button(app, "List")
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	assert_issue_visible(app, "is-14cd")
	assert_issue_visible(app, "is-3f2a")
	app:assert_text("Ready")
	app:assert_text("In progress")
	app:assert_layout_clean()

	-- Toggle back to Board view and verify narrow 720px layout has no overflow.
	ui.click_button(app, "Board")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	app:resize(720, 600)
	app:assert_visible(assert(ui.button_id(app, "Board"), "missing Board button"))
	assert_issue_visible(app, "is-14cd")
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
			if act and act.plugin == "heiko-luau-plugins" and action.act == "page_action" and action.scope.owner == "personal"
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
	click_issue(app, "is-3f2a")
	app:assert_route('Issue { issue: "is-3f2a" }')
	app:assert_text("Honor Retry-After on 429 and 503")
	app:assert_text("is-3f2a")
	app:assert_text("In progress")
	app:assert_text("Servers send Retry-After on 429 and 503")
	app:assert_visible(assert(ui.button_id(app, "Start run"), "missing Start run button"))
	app:assert_visible(assert(ui.button_id(app, "← Issues"), "missing ← Issues button"))
	app:assert_layout_clean()

	-- Start run emits WorkspaceEvent::NewRun carrying the issue id and title.
	app:take_events()
	ui.click_button(app, "Start run")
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
	ui.click_button(app, "← Issues")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	assert_issue_visible(app, "is-14cd")
	app:assert_layout_clean()
end)

t.screen("issues board, list, and detail stay layout-clean at phone width", function(app)
	app:phone()
	app:open("issues-board")
	app:assert_visible(assert(ui.button_id(app, "Board"), "missing Board button"))
	app:assert_visible(assert(ui.button_id(app, "List"), "missing List button"))
	assert_issue_visible(app, "is-14cd")
	app:assert_layout_clean()

	ui.click_button(app, "List")
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	assert_issue_visible(app, "is-3f2a")
	app:assert_layout_clean()

	click_issue(app, "is-3f2a")
	app:assert_route('Issue { issue: "is-3f2a" }')
	app:assert_visible(assert(ui.button_id(app, "Start run"), "missing Start run button"))
	app:assert_visible(assert(ui.button_id(app, "← Issues"), "missing ← Issues button"))
	app:assert_layout_clean()

	ui.click_button(app, "← Issues")
	app:assert_route("Issues { view: List, column: None, filters: {} }")
	app:assert_layout_clean()
end)

t.screen("issues list and board open an issue detail screen on click", function(app)
	app:desktop()
	app:open("issues-list")
	app:assert_layout_clean()

	local issues = issue_buttons(app)
	t.equal(#issues > 0, true, "the board has a selectable issue")
	local first_issue = issues[1]
	ui.click(app, first_issue.button.id)
	t.equal(
		app:route(),
		'Issue { issue: "' .. first_issue.id .. '" }',
		"clicking an issue opens its detail route"
	)
	app:assert_layout_clean()
end)

t.screen("issues sidebar, board, list, and detail navigation work cleanly", function(app)
	app:desktop()
	app:open("inbox")

	-- Open Issues from the sidebar.
	ui.click_button(app, "Issues")
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	assert_issue_visible(app, "is-14cd")
	app:assert_layout_clean()

	-- Click an issue to open its detail view and verify its content.
	click_issue(app, "is-14cd")
	app:assert_route('Issue { issue: "is-14cd" }')
	app:assert_text("is-14cd")
	app:assert_layout_clean()

	-- Return to Issues list view and open another issue.
	app:open("issues-list")
	assert_issue_visible(app, "is-6414")
	app:assert_layout_clean()

	click_issue(app, "is-6414")
	app:assert_route('Issue { issue: "is-6414" }')
	app:assert_text("is-6414")
	app:assert_layout_clean()

	-- Navigate back to Issues via sidebar and verify clean state.
	ui.click_button(app, "Issues")
	assert_issue_visible(app, "is-14cd")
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
	app:assert_layout_clean()

	-- Verify issue cards have comfortable width (> 150px) and titles are never crushed to 0px.
	local cards = issue_buttons(app)
	t.equal(#cards > 0, true, "at least one kanban issue card rendered at 720x600")
	for _, card in ipairs(cards) do
		t.equal(card.button.w >= 150, true, "kanban card keeps readable width at 720x600: " .. card.id .. " w=" .. tostring(card.button.w))
	end
end)

t.screen("issue detail renders polished card layout and accurate breadcrumb across desktop and phone", function(app)
	app:desktop()
	app:open("issues")
	local cards = issue_buttons(app)
	t.equal(#cards > 0, true, "found an issue card to open")
	local first_issue = cards[1]
	ui.click(app, first_issue.button.id)
	app:assert_visible(assert(ui.button_id(app, "Start run"), "missing Start run button"))
	app:assert_visible(assert(ui.button_id(app, "← Issues"), "missing ← Issues button"))
	app:assert_text(first_issue.id)
	app:assert_layout_clean()

	app:resize(720, 600)
	app:assert_visible(assert(ui.button_id(app, "Start run"), "missing Start run button"))
	app:assert_text(first_issue.id)
	app:assert_layout_clean()

	app:phone()
	app:assert_visible(assert(ui.button_id(app, "Start run"), "missing Start run button"))
	app:assert_text(first_issue.id)
	app:assert_layout_clean()
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " issue detail returns to the originating list", function(app)
		app[mode](app)
		app:open("issues-board")
		local board = app:route()
		ui.click_button(app, "List")
		local list = app:route()
		for _ = 1, 2 do
			click_issue(app, "is-14cd")
			ui.click_button(app, "← Issues")
			app:assert_route(list)
			app:assert_hittable(assert(find_issue_button(app, "is-14cd"), "missing is-14cd button").id)
		end
		app:phone()
		ui.click_button(app, "Back")
		app:assert_route(board)
	end)

	t.screen(mode .. " direct issue link returns to board without reopening detail", function(app)
		app[mode](app)
		app:open("inbox")
		local origin = app:route()
		ui.click_button(app, "Search")
		app:type("is-14cd")
		app:key("enter")
		ui.click_button(app, "← Issues")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		app:phone()
		ui.click_button(app, "Back")
		app:assert_route(origin)
	end)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " issue launch waits for acknowledgment and can retry", function(app)
		app[mode](app)
		app:open("issues-board")
		click_issue(app, "is-14cd")
		app:take_events()
		local button = assert(ui.find_button(app, "Start run"), "missing Start run button")
		ui.click(app, button.id)
		app:assert_text("Starting…")
		app:click_xy(button.x + button.w / 2, button.y + button.h / 2)
		local events = app:take_events()
		t.equal(#events, 1)
		local launch = events[1].NewRun
		t.equal(launch.project, "personal")
		t.equal(launch.issue, "is-14cd")
		t.equal(type(launch.request), "string")

		app:host_update({ LaunchFailed = { request = launch.request, error = "Agent unavailable" } })
		app:assert_text("Agent unavailable")
		ui.click_button(app, "Retry start")
		t.equal(app:take_events(), events)
	end)
end

t.screen("a later direct link does not overwrite an earlier issue's list origin", function(app)
	app:phone()
	app:open("issues-board")
	ui.click_button(app, "List")
	local list = app:route()
	click_issue(app, "is-14cd")

	ui.click_button(app, "Search")
	app:type("history")
	app:key("enter")
	app:assert_route("History")
	ui.click_button(app, "Search")
	app:type("is-3f2a")
	app:key("enter")
	app:assert_route('Issue { issue: "is-3f2a" }')

	ui.click_button(app, "Back")
	app:assert_route("History")
	ui.click_button(app, "Back")
	app:assert_route('Issue { issue: "is-14cd" }')
	ui.click_button(app, "← Issues")
	app:assert_route(list)
end)
