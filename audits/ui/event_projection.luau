-- The observation API must distinguish an omitted event from an idle action.
local t = require("heiko").test

for screen, id in pairs({ active = "active-close-backoff", outbox = "outbox-discard-41", plan = "plan-approve-btn" }) do
	t.screen("#152 observe and drain " .. id, function(app)
		app:open(screen)
		app:take_events()
		app:assert_hittable(id)
		app:click(id)
		local seen = app:events()
		local drained = app:take_events()
		t.equal(#seen, 1)
		t.equal(drained, seen)
		t.equal(#app:events(), 0)
	end)
end
