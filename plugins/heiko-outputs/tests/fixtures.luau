-- The demo's run that handed over a latency report and a plot, and what
-- the project's Outputs page draws of every run's.
local heiko = require("heiko")
local t = heiko.test

local DEMO_NOW = "2026-10-12T12:00:00Z"

local REPORT = "reports/latency.md"
local PLOT = "reports/p99.png"

local function demo()
	local r = t.run({
		id = "rerank-latency",
		now = DEMO_NOW,
		files = {
			[REPORT] = string.rep("p99 by stage, before and after the rerank cache.\n", 80),
			[PLOT] = { text = "png", size = 48213 },
		},
	})
	r:tool("output", {
		path = REPORT,
		title = "Latency report",
		note = "p99 fell from 410 ms to 120 ms; the cold-start numbers are in the last table.",
	})
	r:tool("output", { path = PLOT, title = "p99 by stage" })
	r:tool("output", { path = REPORT, title = "Latency report", note = "Added the cold-start table." })
	return r
end

t.fixture("outputs", function()
	local r = demo()
	return { state = r.state, view = r:view(), store = r.store }
end)

t.fixture("saved", function()
	local r = demo()
	r:action("save", { run = "rerank-latency", path = PLOT, version = 1 })
	return { state = r.state, view = r:view(), store = r.store }
end)

t.fixture("page", function()
	local r = demo()
	r:action("save", { run = "rerank-latency", path = PLOT, version = 1 })
	return { page = r:page("outputs", {}), project_data = r:project_data(), store = r.store }
end)
