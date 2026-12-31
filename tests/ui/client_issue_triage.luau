-- Ported Issue triage and proposed-move decisions on Issue detail.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local function find_plugin_act(events, expected_action)
	for _, event in ipairs(events) do
		local act = type(event) == "table" and event.PluginAct or nil
		local action = act and act.action
		if
			act
			and act.plugin == "heiko-luau-plugins"
			and type(action) == "table"
			and action.act == "page_action" and action.scope.owner == "agent-0199b283-f06a-722b-8c75-476700ee1000"
			and action.plugin == "heiko-issues"
			and action.action == expected_action
		then
			return act, action
		end
	end
	return nil, nil
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(
		"client_issue_triage " .. mode .. " dispatches manual moves with reason and proposed-move decisions",
		function(app)
			app[mode](app)
			app:open("client-home")
			app:open("issues-proposed")
			app:take_events()
			require_client_root(app)

			local min_x = mode == "desktop" and 244 or nil
			click_button(app, "List", min_x)
			app:assert_route("Issues { view: List, column: None, filters: {} }")

			-- Open is-7a20 ("Spread out connection rotations with jitter"), which has
			-- manual triage moves (Back to Ready, Block, Close) and proposed move mv-1.
			click_button(app, "Spread out connection rotations with jitter", min_x)
			require_client_root(app, 'Issue { issue: "is-7a20" }')
			app:assert_text("Merged in heiko/heiko-agent")
			app:assert_visible("issue-triage-reason-input")
			app:assert_layout_clean()

			-- Priority change emits exact edit action.
			app:take_events()
			click_button(app, "Priority P4", min_x)
			local prio_ev, prio_act = find_plugin_act(app:take_events(), "edit")
			assert(prio_ev ~= nil and prio_act ~= nil, "Priority P4 emits heiko-issues edit action")
			t.equal(prio_act.args.issue, "is-7a20")
			t.equal(prio_act.args.priority, "P4")
			app:host_update({
				PluginActionFinished = {
					plugin = prio_ev.plugin,
					request = prio_ev.request,
				},
			})
			app:assert_text("Priority P4 applied.")

			-- Manual move to Ready emits exact triage action.
			app:take_events()
			click_button(app, "Back to Ready", min_x)
			local ready_ev, ready_act = find_plugin_act(app:take_events(), "triage")
			assert(ready_ev ~= nil and ready_act ~= nil, "Back to Ready emits triage action")
			t.equal(ready_act.args.issue, "is-7a20")
			t.equal(ready_act.args.to, "ready")

			-- Manual move to Blocked with reason from trusted native slot.
			app:click("issue-triage-reason-input")
			app:type("Waiting on upstream review")
			app:take_events()
			click_button(app, "Block", min_x)
			local block_ev, block_act = find_plugin_act(app:take_events(), "triage")
			assert(block_ev ~= nil and block_act ~= nil, "Block emits triage action")
			t.equal(block_act.args.issue, "is-7a20")
			t.equal(block_act.args.to, "blocked")
			t.equal(block_act.args.reason, "Waiting on upstream review")
			app:host_update({
				PluginActionFinished = {
					plugin = block_ev.plugin,
					request = block_ev.request,
				},
			})
			app:assert_text("Block applied.")

			-- Manual move to Done emits exact triage action.
			app:take_events()
			click_button(app, "Close", min_x)
			local close_ev, close_act = find_plugin_act(app:take_events(), "triage")
			assert(close_ev ~= nil and close_act ~= nil, "Close emits triage action")
			t.equal(close_act.args.issue, "is-7a20")
			t.equal(close_act.args.to, "done")

			-- Confirm proposed move mv-1 emits exact confirm action.
			app:take_events()
			click_button(app, "Move to Done", min_x)
			local confirm_ev, confirm_act = find_plugin_act(app:take_events(), "confirm")
			assert(confirm_ev ~= nil and confirm_act ~= nil, "Move to Done emits confirm action")
			t.equal(confirm_act.args.move, "mv-1")

			-- Refuse proposed move mv-1 emits exact refuse action.
			app:take_events()
			click_button(app, "Leave in In review", min_x)
			local refuse_ev, refuse_act = find_plugin_act(app:take_events(), "refuse")
			assert(refuse_ev ~= nil and refuse_act ~= nil, "Leave in In review emits refuse action")
			t.equal(refuse_act.args.move, "mv-1")
			app:assert_layout_clean()
		end
	)
end

t.screen("client_issue_triage keeps failed move feedback when stale other-issue success arrives", function(app)
	app:desktop()
	app:open("client-home")
	app:open("issues-proposed")
	require_client_root(app)

	click_button(app, "List", 244)
	-- Start a triage move on is-14cd ("Jitter on top of the hint") and keep its request id.
	click_button(app, "Jitter on top of the hint", 244)
	require_client_root(app, 'Issue { issue: "is-14cd" }')
	app:take_events()
	click_button(app, "Close", 244)
	local other_ev = find_plugin_act(app:take_events(), "triage")
	assert(other_ev ~= nil, "Close on is-14cd emits tracked triage action")

	-- Switch to is-7a20 and trigger Block, then reject it.
	click_button(app, "← Issues", 244)
	click_button(app, "Spread out connection rotations with jitter", 244)
	require_client_root(app, 'Issue { issue: "is-7a20" }')
	app:take_events()
	click_button(app, "Block", 244)
	local block_ev = find_plugin_act(app:take_events(), "triage")
	assert(block_ev ~= nil, "Block on is-7a20 emits tracked triage action")

	app:host_update({
		PluginActionFinished = {
			plugin = block_ev.plugin,
			request = block_ev.request,
			error = "Provider rejected block",
		},
	})
	app:assert_text("Provider rejected block")

	-- Stale success for is-14cd must not clear or mark is-7a20's failed move complete.
	app:host_update({
		PluginActionFinished = {
			plugin = other_ev.plugin,
			request = other_ev.request,
		},
	})
	app:assert_text("Provider rejected block")
	t.equal(has_text(app, "Close applied.", 244), false, "other issue success does not leak onto focused issue")
	t.equal(has_text(app, "Block applied.", 244), false, "failed move is not marked complete")
	assert(find_button(app, "Move to Done", 244) ~= nil, "proposed move remains intact after failed manual move")
end)
