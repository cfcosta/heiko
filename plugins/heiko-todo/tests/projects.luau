-- A chat's checklist is its own: chats of several projects, under one
-- run id, each keep the steps they were given, and what one writes,
-- ends or starts again changes no other's list or band.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local PROJECTS = { "alpha", "beta", "gamma" }

local function open()
	local m = { runs = {}, steps = {}, ended = {} }
	for _, project in ipairs(PROJECTS) do
		m.runs[project] = t.run({ id = "r1", project = project })
	end
	return m
end

local function all_done(steps)
	for _, step in ipairs(steps) do
		if step.status ~= "done" then
			return false
		end
	end
	return true
end

local function check(m)
	for _, project in ipairs(PROJECTS) do
		local run, steps = m.runs[project], m.steps[project]
		t.equal(run.state.steps, steps, "the steps of " .. project)
		-- Its band shows from when it has steps, until its run ends with
		-- all of them done.
		local shown = steps ~= nil and not (m.ended[project] and all_done(steps))
		t.equal(run:view().band ~= nil, shown, "the band of " .. project)
	end
end

t.machine("a checklist written in one project is in no other", {
	init = open,
	rules = {
		write = {
			weight = 3,
			run = function(m, d)
				local project = d(g.sampled_from(PROJECTS))
				local steps = {}
				for at = 1, d(g.integers({ min = 1, max = 4 })) do
					table.insert(steps, { text = project .. " step " .. at, status = d(g.sampled_from({ "pending", "done" })) })
				end
				m.runs[project]:tool("todo_write", { steps = steps })
				m.steps[project] = steps
				m.ended[project] = nil
			end,
		},
		-- A message: a list all done goes, any other stays.
		message = function(m, d)
			local project = d(g.sampled_from(PROJECTS))
			m.runs[project]:start({ input = "Go on" })
			m.ended[project] = nil
			if m.steps[project] ~= nil and all_done(m.steps[project]) then
				m.steps[project] = nil
			end
		end,
		ends = function(m, d)
			local project = d(g.sampled_from(PROJECTS))
			m.runs[project]:run_end({ stop = "Stop", turns = 1, cost = 0 })
			m.ended[project] = true
		end,
	},
	invariant = check,
})

t.case("the same run id in two projects keeps two checklists", function()
	local m = open()
	m.runs.alpha:tool("todo_write", { steps = { { text = "Alpha's", status = "pending" } } })
	t.equal(m.runs.beta.state.steps, nil)
	t.equal(m.runs.beta:view().band, nil)
	m.runs.beta:tool("todo_write", { steps = { { text = "Beta's", status = "done" } } })
	m.runs.beta:start({ input = "Thanks" })
	t.equal(m.runs.beta.state.steps, nil)
	t.equal(m.runs.alpha.state.steps, { { text = "Alpha's", status = "pending" } })
end)
