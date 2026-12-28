-- The Ready fixture has one completed repository and one still cloning.
-- A retry can put both back into flight before returning to the app.
local t = require("heiko").test
local g = t.gen

local function clone(app, id, failed)
	app:host_update({
		Setup = { Clone = {
			name = "cfcosta/" .. id,
			state = failed and { Failed = "offline" } or "Ready",
			id = failed and json.null or id,
		} },
	})
end

t.screen_property("onboarding workflow never launches a run on a clone update", function(draw, app)
	local phone = draw(g.booleans())
	local reverse = draw(g.booleans())
	local skip = draw(g.booleans())
	if phone then app:phone() else app:desktop() end
	app:open("ready")
	clone(app, "heiko-agent", true)
	app:take_events()
	app:assert_hittable("Retry clone")
	app:click("Retry clone")
	t.equal(app:take_events(), { { CloneRepos = { repos = { "cfcosta/heiko-agent" }, into = { New = "heiko" } } } })
	local first = reverse and "docbert" or "heiko-agent"
	local last = reverse and "heiko-agent" or "docbert"
	clone(app, first, false)
	t.equal(#require("ui").events(app, "NewRun"), 0)
	if phone then app:desktop() else app:phone() end
	if skip then app:click("Skip to app") end
	clone(app, last, false)
	t.equal(#require("ui").events(app, "NewRun"), 0)
	clone(app, last, false)
	t.equal(#require("ui").events(app, "NewRun"), 0)
	app:assert_route(skip and "Inbox { done: false, item: None }" or "Setup(Ready)")
end, { cases = 8 })
