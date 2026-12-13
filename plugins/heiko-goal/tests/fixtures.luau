-- The goals the demo shows, as the plugin leaves and draws them.
local heiko = require("heiko")
local t = heiko.test
local H = require("test_helpers")

local function goal_run(command, answers, turns)
	local r = H.goal_run(command, answers, turns)
	return { state = r.state, view = r:view() }
end

local GOAL = "All tests in heiko-ai pass and cargo clippy is clean"

t.fixture("working", function()
	return goal_run("/goal " .. GOAL, { 0.03, 0.08 }, { 8, 10 })
end)

t.fixture("met", function()
	return goal_run("/goal " .. GOAL, { 0.03, 0.08, 0.96 }, { 8, 10, 11 })
end)

t.fixture("stopped", function()
	return goal_run("/goal --continuations 2 " .. GOAL, { 0.12, 0.11, 0.11 }, { 9, 11, 13 })
end)

t.fixture("triage", function()
	return goal_run("/goal Every mutant in retry.rs is caught", { 0.2, 0.96 }, { 6, 9 })
end)

t.fixture("lanes", function()
	return goal_run("/goal --continuations 2 Every lane has an owner in lanes.toml", { 0.12, 0.11, 0.11 }, { 9, 11, 13 })
end)
