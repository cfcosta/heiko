-- What the goal says of its run's item in the inbox (ADR 0075), through
-- its row's `waits`: nothing while the goal is checked or paused; the
-- check it was met at; and, stopped unmet, why, with the way on, which
-- takes the item away again.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local goal = require("goal")

-- A decider that answers every check `p()`.
local function decide(p)
	return {
		ask = function()
			return { met = { probability = p() } }, 0
		end,
	}
end

local function stopping(r, turn, tokens)
	r:turn_end({ turn = turn, text = "", calls = array({}), cost = 0, tokens = tokens or 0 })
	return r:before_stop({ text = "done", turn = turn, reason = "stop" })
end

-- What the row says waits, held to the goal as the state keeps it.
local function check_waits(r)
	local kept = r.state.goal
	local view = r:view()
	if kept == nil then
		t.equal(view.row, nil, "no goal, no row")
		return
	end
	local waits = view.row.waits
	if kept.status == "active" or kept.status == "paused" then
		t.equal(waits, nil, "a goal that is " .. kept.status .. " words no item")
	elseif kept.status == "met" then
		t.equal(waits, { line = "Goal met at check " .. #kept.checks })
		t.equal(view.row.tone, "good")
	else
		t.equal(view.row.tone, "bad", "core reads it as stopped short")
		t.equal(waits.prompt, "The goal is not met")
		t.starts_with(waits.line, "The goal is not met, ")
		if kept.exhausted == "budget" then
			t.equal(waits.line, "The goal is not met, its budget is used")
		else
			t.equal(waits.line, "The goal is not met, " .. kept.continuations .. " of " .. kept.max_continuations .. " continuations used")
		end
		local grant = goal.grant(kept)
		t.equal(grant >= 1 and grant <= goal.DEFAULT_CONTINUATIONS, true, "it grants some, ten at most")
		t.equal(waits.answer, {
			label = "Continue, " .. grant .. " more",
			action = "act",
			args = { what = "keep_going" },
			said = "You continued it",
		})
	end
end

t.machine("the goal words its run's item only once it is met or stopped", {
	init = function()
		local world = { p = 0.1, turn = 0 }
		world.run = t.run({
			id = "r1",
			decide = decide(function()
				return world.p
			end),
		})
		return world
	end,
	steps = 25,
	rules = {
		sets = function(w, draw)
			local n = draw(g.integers({ min = 0, max = 4 }))
			local budget = draw(g.sampled_from({ "300k", "5m" }))
			w.run:start({ input = "/goal --continuations " .. n .. " --budget " .. budget .. " the tests pass" })
		end,
		stops = {
			weight = 4,
			run = function(w, draw)
				t.assume(w.run.state.goal ~= nil)
				w.p = draw(g.sampled_from({ 0.1, 0.5, 0.95 }))
				w.turn += 1
				stopping(w.run, w.turn, draw(g.sampled_from({ 0, 1000, 250000 })))
			end,
		},
		pauses = function(w)
			w.run:action("act", { what = "pause" })
		end,
		clears = function(w)
			w.run:action("act", { what = "clear" })
		end,
		-- The item's own answer, as the row gives it: the goal is active
		-- again, with what the label said more, and words no item.
		answers = function(w)
			local row = w.run:view().row
			t.assume(row ~= nil and row.waits ~= nil and row.waits.answer ~= nil)
			local before = w.run.state.goal
			local grant = goal.grant(before)
			w.run:action(row.waits.answer.action, row.waits.answer.args)
			local after = w.run.state.goal
			t.equal(after.status, "active")
			t.equal(after.max_continuations, math.max(before.continuations, before.max_continuations) + grant)
			t.equal(w.run:view().row.waits, nil, "answered, it waits no more")
		end,
	},
	invariant = function(w)
		check_waits(w.run)
	end,
}, { cases = 100 })

-- The demo's two goals, as its inbox says them (docs/design/0075).
t.case("the demo's goals word their items as the boards do", function()
	local function goal_run(command, answers, turns)
		local n = 0
		local r = t.run({
			id = "demo",
			decide = decide(function()
				n += 1
				return answers[n]
			end),
		})
		r:start({ input = command })
		for _, turn in ipairs(turns) do
			stopping(r, turn, 120000)
		end
		r:run_end({ stop = "Stop", turns = 0, cost = 0, text = "done" })
		return r
	end
	local triage = goal_run("/goal Every mutant in retry.rs is caught", { 0.2, 0.96 }, { 6, 9 })
	t.equal(triage:view().row.waits, { line = "Goal met at check 2" })
	local lanes = goal_run("/goal --continuations 2 Every lane has an owner in lanes.toml", { 0.12, 0.11, 0.11 }, { 9, 11, 13 })
	local waits = lanes:view().row.waits
	t.equal(waits.line, "The goal is not met, 2 of 2 continuations used")
	t.equal(waits.prompt, "The goal is not met")
	t.equal(waits.answer.label, "Continue, 2 more")
	lanes:action(waits.answer.action, waits.answer.args)
	t.equal(lanes.state.goal.max_continuations, 4)
	t.equal(lanes.interfaces[#lanes.interfaces], { action = "send", args = { text = goal.KEEP_GOING } })
end)

t.case("a goal out of budget says so, and going on raises both limits", function()
	local r = t.run({
		id = "r1",
		decide = decide(function()
			return 0.1
		end),
	})
	r:start({ input = "/goal --budget 300k the tests pass" })
	stopping(r, 1, 250000)
	stopping(r, 2, 250000)
	local waits = r:view().row.waits
	t.equal(waits.line, "The goal is not met, its budget is used")
	t.equal(waits.answer.label, "Continue, 10 more")
	r:action(waits.answer.action, waits.answer.args)
	t.equal(r.state.goal.max_continuations, 20)
	t.equal(r.state.goal.budget, 500000 + goal.DEFAULT_BUDGET)
end)

-- A goal given no continuations stops at its first check: going on
-- still grants one.
t.case("a goal with no continuations grants one more", function()
	local r = t.run({
		id = "r1",
		decide = decide(function()
			return 0.1
		end),
	})
	r:start({ input = "/goal --continuations 0 the tests pass" })
	t.equal(r.state.goal.max_continuations, 0)
	stopping(r, 1)
	local waits = r:view().row.waits
	t.equal(waits.line, "The goal is not met, 0 of 0 continuations used")
	t.equal(waits.answer.label, "Continue, 1 more")
end)
