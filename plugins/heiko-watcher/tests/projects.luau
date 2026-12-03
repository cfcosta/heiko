-- What the watcher noted is its chat's: chats of several projects, under
-- one run id, each keep the notes of their own conversation, and a check
-- or an answer in one changes no other's notes, band or status.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local watch = require("watch")

local PROJECTS = { "alpha", "beta", "gamma" }
local ON = { enabled = true, family = "chat" }

-- Each project's chat, whose model notes the project it reads.
local function open()
	local m = { runs = {}, noted = {}, asked = {} }
	for _, project in ipairs(PROJECTS) do
		m.asked[project] = 0
		m.runs[project] = t.run({
			id = "r1",
			project = project,
			settings = ON,
			transcript = { { index = 1, role = "user", text = "work in " .. project } },
			infer = function(args)
				m.asked[project] += 1
				t.equal(string.find(args.task, "work in " .. project, 1, true) ~= nil, true, args.task)
				return { ok = true, value = "learn: Seen in " .. project .. ".\ntag: Heads up" }
			end,
		})
	end
	return m
end

local function check(m)
	for _, project in ipairs(PROJECTS) do
		local run = m.runs[project]
		local notes = watch.state(run.state).notes
		t.equal(#notes, m.noted[project] and 1 or 0, "the notes of " .. project)
		t.equal(m.asked[project], m.noted[project] and 1 or 0, "the asks of " .. project)
		for _, note in ipairs(notes) do
			t.equal(note.line, "Seen in " .. project .. ".")
		end
		local view = run:view()
		t.equal(view.status ~= nil, m.noted[project] == true, "the status of " .. project)
	end
end

t.machine("a note taken in one project is in no other", {
	init = open,
	rules = {
		-- A request that is not the 6th step asks nothing.
		step = function(m, d)
			local project = d(g.sampled_from(PROJECTS))
			m.runs[project]:before_request({ replies = d(g.integers({ min = 0, max = 4 })) })
		end,
		sixth = {
			weight = 2,
			run = function(m, d)
				local project = d(g.sampled_from(PROJECTS))
				m.runs[project]:before_request({ replies = 5 })
				m.noted[project] = true
			end,
		},
		message = function(m, d)
			m.runs[d(g.sampled_from(PROJECTS))]:start({ input = "Go on" })
		end,
	},
	invariant = check,
})

t.case("the same run id in two projects keeps two sets of notes", function()
	local m = open()
	m.runs.alpha:before_request({ replies = 5 })
	t.equal(#watch.state(m.runs.alpha.state).notes, 1)
	t.equal(#watch.state(m.runs.beta.state).notes, 0)
	t.equal(m.runs.beta:view().band, nil)
	-- Beta's sixth step still asks: alpha's note did not stand for it.
	m.runs.beta:before_request({ replies = 5 })
	t.equal(m.asked.beta, 1)
	t.equal(m.asked.alpha, 1)
end)
