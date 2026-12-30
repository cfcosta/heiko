local t = require("heiko").test
local app = require("app")

t.case("renders live team snapshot from ctx", function()
	local data = app.init({})
	local view = app.view(data, {
		today = "2026-12-30",
		agents = {
			{ name = "ceo", status = "working", paused = false, queued = 1, used_today = 12000, daily_cap = 1000000 },
			{ name = "writer", status = "paused", paused = true, queued = 0, used_today = 500, daily_cap = 1000000 },
		},
		notices = {},
		issues = {},
		mcp = { { name = "linear", state = "connected", tools = 6 } },
	})
	t.equal(view.title, "Team Console")
	t.equal(#view.pages, 2)
	t.equal(#view.reads, 6)
end)

t.case("pause and say return validated harness effects", function()
	local data = app.init({})
	local next_data, effects = app.update(data, "pause", { agent = "writer" }, {}, {})
	t.equal(next_data.last_action, "paused writer")
	t.equal(#effects, 1)
	t.equal(effects[1].effect, "pause")
	t.equal(effects[1].agent, "writer")

	local _, say_effects = app.update(next_data, "say", {}, {
		target_agent = "ceo",
		message_text = "Check open issues",
	}, {})
	t.equal(#say_effects, 1)
	t.equal(say_effects[1].effect, "say")
	t.equal(say_effects[1].agent, "ceo")
	t.equal(say_effects[1].text, "Check open issues")
end)
