-- The Ready fixture has one completed repository and one still cloning.
-- A retry can put both back into flight before starting the first task.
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

local function launches(app, expected)
	local count = 0
	for _, event in ipairs(app:take_events()) do
		if event.NewRun then
			count += 1
			t.equal(event.NewRun.project, "heiko-agent")
			t.equal(event.NewRun.prompt, "check retry policy")
			t.equal(event.NewRun.model.model, "gpt-6.2-sol")
		end
	end
	t.equal(count, expected)
end

t.screen_property("onboarding workflow launches once after both clones unless skipped", function(draw, app)
	local phone = draw(g.booleans())
	local reverse = draw(g.booleans())
	local skip = draw(g.booleans())
	local keyboard = draw(g.booleans())
	if phone then app:phone() else app:desktop() end
	app:open("ready")
	clone(app, "heiko-agent", true)
	app:click("setup-first-task")
	app:type("check retry policy")
	if keyboard then app:key("enter") else app:click("first-run") end
	app:assert_visible("first-run-waiting")
	launches(app, 0)
	app:assert_hittable("Retry clone")
	app:click("Retry clone")
	t.equal(app:take_events(), { { CloneRepos = { repos = { "cfcosta/heiko-agent" }, into = { New = "heiko" } } } })
	local first = reverse and "docbert" or "heiko-agent"
	local last = reverse and "heiko-agent" or "docbert"
	clone(app, first, false)
	app:assert_visible("first-run-waiting")
	launches(app, 0)
	if phone then app:desktop() else app:phone() end
	if skip then app:click("setup-ready-skip") end
	clone(app, last, false)
	launches(app, skip and 0 or 1)
	clone(app, last, false)
	launches(app, 0)
	app:assert_route(skip and "Inbox { done: false, item: None }" or "NewRun")
end, { cases = 16 })
