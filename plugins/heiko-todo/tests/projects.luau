-- A chat's checklist is its own: chats of several owners, under one
-- run id, each keep the steps they were given, and what one writes,
-- ends or starts again changes no other's list or band.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local steps_mod = require("steps")

local OWNERS = { "alpha", "beta", "gamma" }

local function open()
	local m = { runs = {}, steps = {}, ended = {} }
	for _, owner in ipairs(OWNERS) do
		m.runs[owner] = t.run({ id = "r1", owner = owner })
	end
	return m
end

local function all_done(list)
	return steps_mod.done(list) == #list
end

local function check(m)
	for _, owner in ipairs(OWNERS) do
		local run, steps = m.runs[owner], m.steps[owner]
		t.equal(run.state.steps, steps, "the steps of " .. owner)
		-- Its band shows from when it has steps, until its run ends with
		-- all of them done.
		local shown = steps ~= nil and not (m.ended[owner] and all_done(steps))
		t.equal(run:view().band ~= nil, shown, "the band of " .. owner)
	end
end

t.machine("a checklist written in one workspace is in no other", {
	init = open,
	rules = {
		write = {
			weight = 3,
			run = function(m, d)
				local owner = d(g.sampled_from(OWNERS))
				local steps = {}
				for at = 1, d(g.integers({ min = 1, max = 4 })) do
					table.insert(steps, { text = owner .. " step " .. at, status = d(g.sampled_from({ "pending", "done" })) })
				end
				m.runs[owner]:tool("todo_write", { steps = steps })
				m.steps[owner] = steps
				m.ended[owner] = nil
			end,
		},
		-- A message: a list all done goes, any other stays.
		message = function(m, d)
			local owner = d(g.sampled_from(OWNERS))
			m.runs[owner]:start({ input = "Go on" })
			m.ended[owner] = nil
			if m.steps[owner] ~= nil and all_done(m.steps[owner]) then
				m.steps[owner] = nil
			end
		end,
		ends = function(m, d)
			local owner = d(g.sampled_from(OWNERS))
			m.runs[owner]:run_end({ stop = "Stop", turns = 1, cost = 0 })
			m.ended[owner] = true
		end,
	},
	invariant = check,
})

t.case("the same run id in two owners keeps two checklists", function()
	local m = open()
	m.runs.alpha:tool("todo_write", { steps = { { text = "Alpha's", status = "pending" } } })
	t.equal(m.runs.beta.state.steps, nil)
	t.equal(m.runs.beta:view().band, nil)
	m.runs.beta:tool("todo_write", { steps = { { text = "Beta's", status = "done" } } })
	m.runs.beta:start({ input = "Thanks" })
	t.equal(m.runs.beta.state.steps, nil)
	t.equal(m.runs.alpha.state.steps, { { text = "Alpha's", status = "pending" } })
end)
