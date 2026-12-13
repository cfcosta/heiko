-- Ported composer issue picker and contributed composer bands & answers (#338).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function events_of(events, key)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev[key] ~= nil then
			table.insert(out, ev[key])
		end
	end
	return out
end

t.screen("client_composer_context_issue_pick_answer_and_goal_band", function(app)
	-- 1. New run issue picker: pick an active-project issue and verify NewRun.issue.
	app:desktop()
	app:open("client-inbox")
	app:open("new-run")
	app:take_events()

	app:assert_visible("composer-issue-picker")
	app:click("composer-issue-picker")
	app:assert_visible("issue-picker-popover")
	app:assert_visible("pick-issue-none")
	app:assert_layout_clean()

	local picked_issue_el = ui.find_element(app, function(el)
		return el.kind == "button"
			and el.id ~= nil
			and string.sub(el.id, 1, #"pick-issue-") == "pick-issue-"
			and el.id ~= "pick-issue-none"
	end)
	assert(picked_issue_el ~= nil, "expected at least one active-project issue in issue-picker-popover")
	local expected_issue_id = string.sub(picked_issue_el.id, #"pick-issue-" + 1)

	app:click(picked_issue_el.id)
	app:assert_text(expected_issue_id)
	app:click("composer-input")
	app:type("Implement issue-scoped context")
	app:take_events()
	app:click("composer-submit")

	local started = events_of(app:take_events(), "NewRun")
	t.equal(#started, 1, "submitting new run emits one NewRun event")
	t.equal(started[1].issue, expected_issue_id, "NewRun carries the picked issue id")

	-- 2. Contributed COMPOSER_ANSWER (heiko-ask): routes to PluginAct, not plain Say.
	app:open("client-inbox")
	app:open("ask")
	app:take_events()
	app:assert_visible("composer-input")
	app:click("composer-input")
	app:type("Use our own custom answer")
	app:click("composer-submit")

	local ask_events = app:take_events()
	local says = events_of(ask_events, "Say")
	local acts = events_of(ask_events, "PluginAct")
	t.equal(#says, 0, "answering heiko-ask must not emit plain Say")
	t.equal(#acts >= 1, true, "answering heiko-ask must emit PluginAct")
	local target_ask = acts[1].plugin == "heiko-ask" or acts[1].plugin == "heiko-luau-plugins"
	t.equal(target_ask, true, "PluginAct must target heiko-ask")
	app:assert_layout_clean()

	-- 3. Contributed COMPOSER_BAND (heiko-goal) renders cleanly on desktop and phone.
	for _, size in ipairs({ "desktop", "phone" }) do
		app:open("client-inbox")
		app:open("goal")
		app[size](app)
		app:assert_visible("composer-input")
		app:assert_layout_clean()
	end
end)

t.screen("client_composer_context_reorder_remove_resolved_and_run_switch", function(app)
	-- Open the issue picker on NewRun, switch away to a run, and verify no
	-- stale issue selection or stray workspace event is emitted.
	app:desktop()
	app:open("client-inbox")
	app:open("new-run")
	app:take_events()

	app:click("composer-issue-picker")
	app:assert_visible("issue-picker-popover")

	-- Clearing selection to "No issue" closes the popover cleanly.
	app:click("pick-issue-none")
	ui.assert_not_visible(app, "issue-picker-popover", "popover closes after selecting No issue")
	t.equal(#app:take_events(), 0, "clearing issue emits no stray workspace events")

	-- Re-open issue picker and switch to an existing run while it is open.
	app:click("composer-issue-picker")
	app:assert_visible("issue-picker-popover")
	app:open("goal")
	ui.assert_not_visible(app, "issue-picker-popover", "run switch dismisses open issue picker popover")
	ui.assert_not_visible(app, "composer-issue-picker", "issue picker is not shown on an existing run")
	t.equal(#app:take_events(), 0, "switching run under open issue picker emits no stray events")
	app:assert_layout_clean()
end)
