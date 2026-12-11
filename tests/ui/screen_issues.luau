-- Interactive screen tests for Issues board/list, proposed moves, and Issue detail.
local heiko = require("heiko")
local t = heiko.test

t.screen("issues board groups by column, toggles to list, and handles proposed moves", function(app)
	app:desktop()
	app:open("issues-proposed")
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

	-- Require the seeded proposed move and both exact plugin actions.
	local confirm_id = nil
	local refuse_id = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 13) == "move-confirm-" then
			confirm_id = el.id
		elseif el.kind == "button" and string.sub(el.id, 1, 12) == "move-refuse-" then
			refuse_id = el.id
		end
	end
	t.equal(confirm_id ~= nil, true, "the proposed move has a Confirm button")
	do
		app:click(confirm_id)
		local confirm_events = app:take_events()
		local saw_confirm = false
		for _, ev in ipairs(confirm_events) do
			local act = type(ev) == "table" and ev.PluginAct or nil
			local action = act and act.action
			if act and act.plugin == "heiko-luau-plugins" and action.act == "project_action"
				and action.plugin == "heiko-issues" and action.action == "confirm" and action.args.move == "mv-1" then
				saw_confirm = true
			end
		end
		t.equal(saw_confirm, true, "confirming a proposed move emits PluginAct")
	end
	t.equal(refuse_id ~= nil, true, "the proposed move has a Refuse button")
	do
		app:click(refuse_id)
		local refuse_events = app:take_events()
		local saw_refuse = false
		for _, ev in ipairs(refuse_events) do
			local act = type(ev) == "table" and ev.PluginAct or nil
			local action = act and act.action
			if act and act.plugin == "heiko-luau-plugins" and action.act == "project_action"
				and action.plugin == "heiko-issues" and action.action == "refuse" and action.args.move == "mv-1" then
				saw_refuse = true
			end
		end
		t.equal(saw_refuse, true, "refusing a proposed move emits PluginAct")
	end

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
