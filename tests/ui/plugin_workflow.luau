local t = require("heiko").test
local g = t.gen

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function actions(app, plugin, count)
	local found = {}
	for _, event in ipairs(app:take_events()) do
		if not event.Ui then
			t.equal(event.PluginAct.plugin, plugin)
			table.insert(found, event.PluginAct.action)
		end
	end
	t.equal(#found, count)
	return found[1]
end

t.screen_property("agent workflow keeps configuration across create rejection and retry", function(draw, app)
	local phone = draw(g.booleans())
	local model = draw(g.sampled_from({ "gpt-6.2-sol", "gpt-6.1-mini", "gpt-5.4", "gpt-5.4-mini" }))
	local caps = { ["250k"] = 250000, ["500k"] = 500000, ["1M"] = 1000000, ["2M"] = 2000000, ["5M"] = 5000000 }
	local windows = { ["10 s"] = 10, ["30 s"] = 30, ["1 min"] = 60, ["5 min"] = 300 }
	local cap = draw(g.sampled_from({ "250k", "500k", "1M", "2M", "5M" }))
	local window = draw(g.sampled_from({ "10 s", "30 s", "1 min", "5 min" }))
	if phone then app:phone() else app:desktop() end
	app:open("agents")
	click(app, "New agent")
	app:take_events()
	click(app, "Start it")
	actions(app, "heiko-agents", 0)
	local prefix = "plugin-input-heiko-agents-new-agent-"
	click(app, prefix .. "name.draft")
	app:type("test-agent")
	click(app, prefix .. "purpose.draft")
	app:type("review my tests")
	click(app, model)
	click(app, cap)
	click(app, window)
	for attempt = 1, 2 do
		click(app, "Start it")
		local act = actions(app, "heiko-agents", 1)
		t.equal(act.act, "create")
		t.equal(act.name, "test-agent")
		t.equal(act.purpose, "review my tests")
		t.equal(act.model, model)
		t.equal(act.daily_cap, caps[cap])
		t.equal(act.window_secs, windows[window])
		if attempt == 1 then
			if phone then app:desktop() else app:phone() end
			app:assert_text("Starting it…")
			app:click("Starting it…")
			actions(app, "heiko-agents", 0)
			app:host_update({ PluginReply = { plugin = "heiko-agents", reply = { error = "offline" } } })
			app:assert_text("offline")
		end
	end
end, { cases = 12 })

t.screen_property("schedule workflow targets the displayed run with the selected delay", function(draw, app)
	local phone = draw(g.booleans())
	local delay = draw(g.sampled_from({ "In 1 hour", "In 3 hours", "Tomorrow" }))
	local seconds = { ["In 1 hour"] = 3600, ["In 3 hours"] = 10800, Tomorrow = 86400 }
	local note = draw(g.sampled_from({ "review", "check π and 🚀" }))
	if phone then app:phone() else app:desktop() end
	app:open("scheduled-composing")
	if phone then click(app, "btn-inspector") end
	app:take_events()
	click(app, "plugin-input-heiko-luau-plugins-heiko-schedule/heiko-schedule-note.draft")
	app:type(note)
	click(app, delay)
	local act = actions(app, "heiko-luau-plugins", 1)
	t.equal(act.plugin, "heiko-schedule")
	t.equal(act.action, "create")
	t.equal(act.project, "heiko-agent")
	t.equal(act.run, "scheduled-review")
	t.equal(act.args.seconds, seconds[delay])
	t.equal(act.args.drafts["heiko-schedule-note"], note)
end, { cases = 12 })
