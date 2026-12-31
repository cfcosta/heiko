local t = require("heiko").test
local g = t.gen
local checkout = require("checkout")

t.screen_property("onboarding workflow never launches a run on a clone update", function(draw, app)
	local phone = draw(g.booleans())
	local reverse = draw(g.booleans())
	local skip = draw(g.booleans())
	if phone then app:phone() else app:desktop() end
	local pair = checkout.pick_pair(app)
	local first = pair[if reverse then "team/api" else "team/web"]
	local last = pair[if reverse then "team/web" else "team/api"]
	checkout.complete(app, first, "Added")
	t.equal(#app:take_events(), 0)
	if phone then app:desktop() else app:phone() end
	if skip then app:click("Back to repositories") end
	checkout.complete(app, last, "Added")
	checkout.complete(app, first, "Failed")
	checkout.complete(app, last, "Failed")
	t.equal(#app:take_events(), 0)
	app:assert_route("Issues { view: Board, column: None, filters: {} }")
	require("ui").assert_not_hittable(app, "Retry clone")
end, { cases = 8 })
