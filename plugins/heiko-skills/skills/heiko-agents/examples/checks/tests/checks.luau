local t = require("heiko").test

local function result(failed)
	return { checks = { { id = "7", failed = failed } } }
end

t.case("existing failures form the baseline", function()
	local agent = t.agent({})
	t.equal(#agent:poll("build", result(true)), 0)
	t.equal(#agent:poll("build", result(true)), 0)
end)

t.case("a check first seen healthy can fail later", function()
	local agent = t.agent({})
	t.equal(#agent:poll("build", result(false)), 0)
	local events = agent:poll("build", result(true))
	t.equal(#events, 1)
	t.equal(events[1].id, "build:7")
	t.equal(#agent:poll("build", result(true)), 0)
end)
