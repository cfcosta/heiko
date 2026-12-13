-- Ported Plan screen with version-bound approval and Plan First integration (#354).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, has_text, require_client_root =
	ui.find_button, ui.click_button, ui.has_text, ui.assert_default_root

local function assert_no_approval_events(events, context)
	for _, ev in ipairs(events) do
		if type(ev) == "table" then
			t.equal(ev.Say, nil, context .. ": must not emit Say")
			t.equal(ev.PluginAct, nil, context .. ": must not emit PluginAct")
		end
	end
end

t.screen(
	"client_plan_screen approves normal plan and Plan First fixture with exact run, version, single event, Back, and provider step at both widths",
	function(app)
		-- 1. Desktop width: normal plan approval + provider step + Back.
		app:desktop()
		app:open("client-inbox")
		app:open("plan")
		require_client_root(app)
		app:take_events()

		app:host_update({
			PluginFold = {
				run = "retry-after",
				plugin = "heiko-luau-plugins",
				body = {
					kind = "view",
					plugin = "plan-steps-provider",
					view = {
						plan_steps = {
							piece = "text",
							text = "Provider step check",
						},
					},
				},
			},
		})

		app:assert_text("Provider step check")
		assert(find_button(app, "Approve plan", 244) ~= nil, "desktop: Approve button visible")
		assert(find_button(app, "Back to run", 244) ~= nil, "desktop: Back to run button visible")
		app:assert_layout_clean()

		click_button(app, "Approve plan", 244)
		local say_events = ui.events(app, "Say")
		t.equal(#say_events, 1, "desktop: normal Approve emits exactly one Say event")
		t.equal(say_events[1].run, "retry-after", "desktop: Say targets exact run")
		t.equal(
			say_events[1].text,
			"Approve the plan and proceed.",
			"desktop: Say uses exact host-owned approval message"
		)

		t.equal(find_button(app, "Approve plan", 244), nil, "desktop: Approve hides after single send")
		app:assert_layout_clean()

		-- Verify provider step also renders cleanly at phone width before navigating back.
		app:phone()
		app:assert_text("Provider step check")
		app:assert_layout_clean()

		click_button(app, "Back to run")
		t.equal(app:route(), 'Run(RunId("retry-after"))', "phone: Back to run navigates to run route")
		assert_no_approval_events(app:take_events(), "phone back to run")

		-- 2. Desktop width: Plan First fixture (heiko-plan proposed v1).
		app:desktop()
		app:open("plan-first")
		app:open("plan")
		require_client_root(app)
		app:take_events()

		local approve_v1 = find_button(app, "Approve v1", 244)
		assert(approve_v1 ~= nil, "desktop: Plan First shows Approve v1 button")
		app:assert_layout_clean()

		app:click(approve_v1.id)
		local all_events = app:take_events()
		local plugin_acts = {}
		for _, ev in ipairs(all_events) do
			if type(ev) == "table" then
				t.equal(ev.Say, nil, "desktop: Plan First approve must not emit Say")
				if ev.PluginAct ~= nil then
					table.insert(plugin_acts, ev.PluginAct)
				end
			end
		end
		t.equal(#plugin_acts, 1, "desktop: Plan First approve emits exactly one PluginAct")
		t.equal(plugin_acts[1].plugin, "heiko-luau-plugins", "desktop: targets heiko-luau-plugins")
		t.equal(plugin_acts[1].action.plugin, "heiko-plan", "desktop: targets heiko-plan")
		t.equal(plugin_acts[1].action.action, "approve", "desktop: dispatches approve")
		t.equal(plugin_acts[1].action.args.version, 1, "desktop: carries exact plan version 1")
		t.equal(plugin_acts[1].action.run, "retry-after", "desktop: carries exact run id")
		app:assert_layout_clean()

		-- 3. Phone width: Plan First edited fixture (heiko-plan proposed v2) + Back.
		app:phone()
		app:open("plan-first-edited")
		app:open("plan")
		require_client_root(app)
		app:take_events()

		local approve_v2 = find_button(app, "Approve v2")
		assert(approve_v2 ~= nil, "phone: Plan First edited shows Approve v2 button")
		app:assert_layout_clean()

		app:click(approve_v2.id)
		local phone_acts = ui.events(app, "PluginAct")
		t.equal(#phone_acts, 1, "phone: Plan First approve emits exactly one PluginAct")
		t.equal(phone_acts[1].action.plugin, "heiko-plan", "phone: targets heiko-plan")
		t.equal(phone_acts[1].action.action, "approve", "phone: dispatches approve")
		t.equal(phone_acts[1].action.args.version, 2, "phone: carries exact plan version 2")
		t.equal(phone_acts[1].action.run, "retry-after", "phone: carries exact run id")

		click_button(app, "Back to run")
		t.equal(app:route(), 'Run(RunId("retry-after"))', "phone: Back to run navigates to run route")
		assert_no_approval_events(app:take_events(), "phone back after v2")
	end
)

t.screen(
	"client_plan_screen rejects replaced plan, run switch, double send, redraw, and hidden or denied shortcut",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("plan-first")
		app:open("plan")
		require_client_root(app)
		app:take_events()

		-- 1. Replace plan v1 with v2: old v1 button disappears and v2 appears; redraw emits 0 events.
		app:assert_text("Approve v1")
		app:host_update({
			PluginFold = {
				run = "retry-after",
				plugin = "heiko-luau-plugins",
				body = {
					kind = "state",
					plugin = "heiko-plan",
					state = {
						plan = {
							state = "proposed",
							versions = {
								{ n = 1, by = "agent", text = "Old plan v1" },
								{ n = 2, by = "you", text = "Replaced plan v2" },
							},
						},
					},
				},
			},
		})
		t.equal(has_text(app, "Approve v1", 244), false, "replaced plan drops Approve v1")
		app:assert_text("Approve v2")
		app:assert_layout_clean()
		assert_no_approval_events(app:take_events(), "plan replacement")

		-- 2. Approve v2 once -> single event, then double-send / redraw / shortcut emit 0 events.
		click_button(app, "Approve v2", 244)
		local acts = ui.events(app, "PluginAct")
		t.equal(#acts, 1, "Approve v2 emits exactly one PluginAct")
		t.equal(acts[1].action.args.version, 2, "approval carries exact v2 version")

		t.equal(find_button(app, "Approve v2", 244), nil, "Approve button hidden after send")
		app:phone()
		app:desktop()
		app:key("enter", { "ctrl" })
		app:key("enter", { "meta" })
		assert_no_approval_events(app:take_events(), "post-approval redraw and shortcut")

		-- 3. Approved / drafting / editing fixtures hide Approve and refuse shortcuts.
		for _, fixture in ipairs({ "plan-first-approved", "plan-first-drafting", "plan-first-editing" }) do
			app:open(fixture)
			app:open("plan")
			require_client_root(app)
			app:take_events()
			t.equal(find_button(app, "Approve plan", 244), nil, fixture .. " hides Approve plan")
			t.equal(find_button(app, "Approve v1", 244), nil, fixture .. " hides Approve v1")
			t.equal(find_button(app, "Approve v2", 244), nil, fixture .. " hides Approve v2")
			app:key("enter", { "ctrl" })
			app:key("enter", { "meta" })
			assert_no_approval_events(app:take_events(), fixture .. " shortcut")
		end

		-- 4. Switching away to another route and back keeps approved v2 suppressed.
		app:open("inbox")
		app:open("plan-first-approved")
		app:open("plan")
		require_client_root(app)
		t.equal(find_button(app, "Approve v2", 244), nil, "approved plan stays hidden after route switch")
		click_button(app, "Back to run", 244)
		assert_no_approval_events(app:take_events(), "back after route switch")
	end
)
