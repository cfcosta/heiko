local t = require("heiko").test
local g = t.gen
local delivery = require("delivery")

t.case("the batching window includes its exact endpoint", function()
	local r = t.run({})
	local input = { now = 1029, oldest = 1000, window_secs = 30 }
	t.equal(r:agent_policy("decide_delivery", input), { kind = "wait" })
	input.now += 1
	t.equal(r:agent_policy("decide_delivery", input), { kind = "send", retry_secs = 30 })
end)

t.property("a queued event waits a full window from its timestamp", function(draw)
	local oldest = draw(g.integers({ min = 1000, max = 5000 }))
	local window = draw(g.integers({ min = 0, max = 300 }))
	local late = draw(g.integers({ min = -400, max = 400 }))
	local out = delivery.decide({ now = oldest + window + late, oldest = oldest, window_secs = window })
	if late < 0 then
		t.equal(out, { kind = "wait" })
	else
		t.equal(out, { kind = "send", retry_secs = 30 })
	end
end)
