local t = require("heiko").test
local g = t.gen
local models = { "gpt-6.2-sol", "gpt-6-luna", "gpt-6.3-astra", "gpt-6.1-terra" }
local efforts = { "low", "medium", "high", "max" }

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function pick(app, kind, choice)
	click(app, "composer-" .. kind .. "-picker")
	click(app, "pick-" .. kind .. "-" .. choice)
end

local function submit(app, button, model, effort)
	click(app, button)
	local sent = {}
	for _, event in ipairs(app:take_events()) do
		if event.NewRun then table.insert(sent, event.NewRun) end
	end
	t.equal(#sent, 1)
	t.equal(sent[1].prompt, "review")
	t.equal(sent[1].model.model, model)
	t.equal(sent[1].model.effort, effort)
	return sent[1].request
end

local function history(app, phone, model, effort, other)
	if phone then app:phone() else app:desktop() end
	app:open("new-run")
	click(app, "composer-input")
	app:type("review")
	pick(app, "model", model)
	pick(app, "effort", effort)
	local id = submit(app, "composer-submit", model, effort)
	app:host_update({ LaunchFailed = { request = id, error = "offline" } })
	if phone then app:desktop() else app:phone() end
	pick(app, "model", other)
	pick(app, "effort", effort == "low" and "high" or "low")
	submit(app, "launch-retry-" .. id, model, effort)
end

t.screen_property("model workflow retries the original selection after changing defaults", function(draw, app)
	history(app, draw(g.booleans()), draw(g.sampled_from(models)), draw(g.sampled_from(efforts)), draw(g.sampled_from(models)))
end, { cases = 16 })
