-- A goal is its chat's: chats of several projects, under one run id,
-- each keep the goal they were set, and setting, clearing or checking
-- one changes no other's goal, banner or notes.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local goal = require("goal")

local PROJECTS = { "alpha", "beta", "gamma" }

-- A decider that never finds a goal met, counting what it was asked by
-- the goal it was asked of.
local function open()
	local m = { runs = {}, goals = {}, asked = {} }
	for _, project in ipairs(PROJECTS) do
		m.asked[project] = {}
		m.runs[project] = t.run({
			id = "r1",
			project = project,
			decide = {
				ask = function(request)
					table.insert(m.asked[project], request.state.goal)
					return { met = { probability = 0 } }, 0
				end,
			},
		})
	end
	return m
end

local function check(m)
	for _, project in ipairs(PROJECTS) do
		local kept = m.runs[project].state.goal
		t.equal(kept and kept.condition, m.goals[project], "the goal of " .. project)
		for _, condition in ipairs(m.asked[project]) do
			t.equal(string.sub(condition, 1, #project), project, project .. " was checked on another's goal")
		end
	end
end

t.machine("a goal set in one project is in no other", {
	init = open,
	rules = {
		set = {
			weight = 3,
			run = function(m, d)
				local project = d(g.sampled_from(PROJECTS))
				local condition = project .. " holds " .. d(g.integers({ min = 1, max = 3 }))
				local started = m.runs[project]:start({ input = "/goal " .. condition })
				t.equal(started, heiko.start({ input = goal.set_input(condition) }))
				m.goals[project] = condition
			end,
		},
		clear = function(m, d)
			local project = d(g.sampled_from(PROJECTS))
			m.runs[project]:start({ input = "/goal clear" })
			m.goals[project] = nil
		end,
		-- The model stops: only a chat with an active goal is sent on.
		stop = {
			weight = 2,
			run = function(m, d)
				local project = d(g.sampled_from(PROJECTS))
				local run = m.runs[project]
				run:start({ input = "Go on" })
				run:turn_end({ turn = 1, text = "Done?", calls = {}, cost = 0, tokens = 10 })
				local before = #m.asked[project]
				local decision = run:before_stop({ text = "Done?", turn = 1, reason = "stop" })
				local kept = run.state.goal
				if m.goals[project] == nil then
					t.equal(decision, nil)
					t.equal(#m.asked[project], before)
				elseif kept.status == "active" then
					t.equal(decision.decision, "continue")
					t.equal(string.find(decision.message, "Goal: " .. m.goals[project], 1, true) ~= nil, true)
				end
			end,
		},
	},
	invariant = check,
})

t.case("the same run id in two projects keeps two goals", function()
	local m = open()
	m.runs.alpha:start({ input = "/goal alpha holds 1" })
	t.equal(m.runs.beta.state.goal, nil)
	t.equal(m.runs.beta:before_stop({ text = "Done", turn = 1, reason = "stop" }), nil)
	m.runs.beta:start({ input = "/goal beta holds 1" })
	m.runs.beta:start({ input = "/goal clear" })
	t.equal(m.runs.beta.state.goal, nil)
	t.equal(m.runs.alpha.state.goal.condition, "alpha holds 1")
	t.equal(m.runs.alpha.state.goal.status, "active")
	t.equal(m.asked.beta, {})
end)
