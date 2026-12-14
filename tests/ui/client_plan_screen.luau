-- Ported Plan screen with version-bound approval (#354).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, click_button, require_client_root =
	ui.find_button, ui.click_button, ui.assert_default_root

local function assert_no_approval_events(events, context)
	for _, ev in ipairs(events) do
		if type(ev) == "table" then
			t.equal(ev.Say, nil, context .. ": must not emit Say")
			t.equal(ev.PluginAct, nil, context .. ": must not emit PluginAct")
		end
	end
end

t.screen(
	"client_plan_screen approves normal plan with exact run, single event, Back, and provider step at both widths",
	function(app)
		-- Desktop width: normal plan approval + provider step + Back.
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
	end
)
