-- The observation API must distinguish an omitted event from an idle action.
local t = require("heiko").test
local ui = require("ui")

for _, case in ipairs({
	{ screen = "active", name = "active-close-backoff", target = function(app) return assert(ui.find_button(app, "Close", 244), "missing Close button").id end },
	{ screen = "outbox", name = "outbox-discard-41", target = function(_) return "outbox-discard-41" end },
	{ screen = "plan", name = "plan-approve-btn", target = function(app) return assert(ui.find_button(app, "Approve plan", 244), "missing Approve plan button").id end },
}) do
	t.screen("#152 observe and drain " .. case.name, function(app)
		app:open(case.screen)
		app:take_events()
		local id = case.target(app)
		app:assert_hittable(id)
		app:click(id)
		local seen = app:events()
		local drained = app:take_events()
		t.equal(#seen, 1)
		t.equal(drained, seen)
		t.equal(#app:events(), 0)
	end)
end

t.screen("#152 draft edits retain their payload through a peek and drain", function(app)
	app:desktop()
	app:open("run")
	app:take_events()
	app:click("composer-input")
	app:type("new draft")
	local seen = app:events()
	local event = seen[#seen].Ui.event
	t.equal(event.plugin, "heiko-composer")
	t.equal(event.value, "new draft")
	t.equal(app:take_events(), seen)
	t.equal(#app:events(), 0)
end)

t.screen("#152 Retry is observable as a local pairing event", function(app)
	app:open("pair-unreachable")
	app:take_events()
	app:click("Try again")
	t.equal(app:take_events(), { { Pair = "Retry" } })
end)

t.screen("#152 draining a redacted typed pairing request still lets it be answered", function(app)
	app:open("pair")
	app:click("Enter address")
	app:click("input-pair-code")
	app:type("K7QM-2XPA")
	app:click("input-pair-address")
	app:type("192.168.1.10:7443")
	app:take_events()
	app:click("pair-connect-btn")
	local request = { Pair = { Typed = { address = "192.168.1.10:7443" } } }
	t.equal(app:events(), { request })
	t.equal(app:take_events(), { request })
	app:assert_route("Pair(Address)")
	app:answer_pairing()
	app:assert_route("Pair(Paired)")
end)
