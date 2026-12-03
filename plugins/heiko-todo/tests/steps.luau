local heiko = require("heiko")
local t = heiko.test
local g = t.gen

-- What a call folded away draws: no line, and no body.
local function away(call)
	t.equal(call.line, false)
	t.equal(call.body, nil)
end

t.case("keeps the steps it is given, replaced whole", function()
	local run = t.run({})
	run:tool("todo_write", { steps = { { text = "read", status = "done" }, { text = "fix", status = "in_progress" } } })
	run:tool("todo_write", { steps = { { text = "test", status = "pending" } } })
	t.equal(run.state.steps, { { text = "test", status = "pending" } })
end)

t.case("strips redundant leading step numbering while keeping decimals and years", function()
	local run = t.run({})
	run:tool("todo_write", {
		steps = {
			{ text = "1. First step", status = "done" },
			{ text = "2) Second step", status = "in_progress" },
			{ text = "1.5x faster build", status = "pending" },
			{ text = "2026 release notes", status = "pending" },
		},
	})
	t.equal(run.state.steps, {
		{ text = "First step", status = "done" },
		{ text = "Second step", status = "in_progress" },
		{ text = "1.5x faster build", status = "pending" },
		{ text = "2026 release notes", status = "pending" },
	})
end)

t.case("run_end collapses incomplete steps and clears finished ones", function()
	local run = t.run({ id = "r1" })
	run:tool("todo_write", {
		steps = {
			{ text = "Read", status = "done" },
			{ text = "Verify", status = "in_progress" },
		},
	}, "c1")
	t.equal(run:view().band.open, true)
	run:run_end({ stop = "Stop", turns = 2, cost = 0 })
	t.equal(run:view().band.open, false)
	-- Next turn reopens it.
	run:start({ input = "continue" })
	t.equal(run:view().band.open, true)
	-- When all done, run_end clears the band completely.
	run:tool("todo_write", {
		steps = {
			{ text = "Read", status = "done" },
			{ text = "Verify", status = "done" },
		},
	}, "c2")
	run:run_end({ stop = "Stop", turns = 3, cost = 0 })
	t.equal(run:view().band, nil)
end)

t.property("leading numbering is stripped and run_end collapses or clears any step list", function(draw)
	local count = draw(g.integers({ min = 1, max = 6 }))
	local in_prog = draw(g.integers({ min = 0, max = count }))
	local list = {}
	for n = 1, count do
		local prefix = draw(g.sampled_from({ "", n .. ". ", n .. ") ", "  " .. n .. ". " }))
		local body = draw(g.sampled_from({ "Check CI", "Fix plan", "1.5x faster", "2026 release" }))
		local status = n == in_prog and "in_progress" or draw(g.sampled_from({ "done", "pending" }))
		table.insert(list, { text = prefix .. body, status = status })
	end
	local run = t.run({ id = "r1" })
	run:tool("todo_write", { steps = list }, "c1")
	local all_done = true
	for _, kept in ipairs(run.state.steps) do
		t.equal(string.match(kept.text, "^%s*%d+[%.%)]%s+") == nil, true, "no redundant number prefix: " .. kept.text)
		if kept.status ~= "done" then
			all_done = false
		end
	end
	t.equal(run:view().band.open, true, "open while running")
	run:run_end({ stop = "Stop", turns = 1, cost = 0 })
	local after = run:view().band
	if all_done then
		t.equal(after, nil, "cleared when all done")
	else
		t.equal(after.open, false, "collapsed when incomplete")
		run:start({ input = "continue" })
		t.equal(run:view().band.open, true, "reopens on next turn")
	end
end, { cases = 200 })

-- What the steps were before the call, kept when it is refused.
local BEFORE = { { text = "earlier", status = "done" } }

-- A right step, in progress often, with no status (pending) now and then.
local right = g.records({
	text = g.sampled_from({ "read", "fix it" }),
	status = g.sampled_from({ "in_progress", "pending", "done", "in_progress" }),
})
local unstated = g.records({ text = g.just("test") })

-- A step the model might send: mostly a right one, sometimes its text or
-- status wrong, or not a table at all.
local step = g.one_of({
	right,
	right,
	unstated,
	g.records({
		text = g.sampled_from({ "read", "", false, 3 }),
		status = g.optional(g.sampled_from({ "in_progress", "done", "doing", 2 })),
	}),
	g.sampled_from({ "read", 7 }),
})

-- What a list of steps comes to: the steps kept, each with its status
-- (pending when it has none), or the words that say why the first thing
-- wrong is.
local function expected(list)
	if type(list) ~= "table" then
		return nil, "steps are a list of { text, status }"
	end
	local kept, going = {}, 0
	for at, given in ipairs(list) do
		if type(given) ~= "table" or type(given.text) ~= "string" or given.text == "" then
			return nil, "step " .. at .. " needs its text"
		end
		local status = given.status or "pending"
		if status ~= "pending" and status ~= "in_progress" and status ~= "done" then
			return nil, "step " .. at .. " has the status `" .. tostring(status) .. "`"
		end
		if status == "in_progress" then
			going += 1
		end
		kept[at] = { text = given.text, status = status }
	end
	if going > 1 then
		return nil, "at most one step is in progress; " .. going .. " are"
	end
	return kept
end

-- Any list is taken iff every step has text and a known status and at
-- most one is in progress: then it is the run's steps, normalised; else
-- the error says the first thing wrong and the steps are as they were.
t.property("takes a list of steps iff it is one, and says why not", function(draw)
	local list = draw(g.one_of({ g.lists(step, { max = 6 }), g.sampled_from({ "steps", 1 }) }))
	local want, why = expected(list)
	local run = t.run({ state = { steps = table.clone(BEFORE) } })
	local ok, err = pcall(function()
		run:tool("todo_write", { steps = list })
	end)
	t.equal(ok, want ~= nil, "taken")
	if ok then
		t.equal(run.state.steps, want, "kept")
	else
		t.equal(string.find(tostring(err), why, 1, true) ~= nil, true, tostring(err) .. " says " .. why)
		t.equal(run.state.steps, BEFORE, "unchanged")
	end
end, { cases = 300 })

t.case("refuses two steps in progress, and says how many are", function()
	local ok, err = pcall(function()
		t.run({}):tool("todo_write", { steps = { { text = "a", status = "in_progress" }, { text = "b", status = "in_progress" } } })
	end)
	t.equal(ok, false)
	t.equal(string.find(err, "at most one step is in progress; 2 are", 1, true) ~= nil, true, err)
end)

t.case("its band says the step it is on and which of how many", function()
	local run = t.run({ state = { steps = { { text = "read", status = "done" }, { text = "fix", status = "in_progress" } } } })
	local lead = run:view().band.lead
	t.equal({ lead[2].text, lead[3].text }, { "2 of 2", "fix" })
end)

t.case("its view says the step in progress, for the run's header", function()
	local run = t.run({ state = { steps = { { text = "read", status = "done" }, { text = "fix", status = "in_progress" } } } })
	t.equal(run:view().doing, "fix")
	run = t.run({ state = { steps = { { text = "read", status = "done" }, { text = "fix", status = "pending" } } } })
	t.equal(run:view().doing, nil)
end)

t.case("a message keeps a list with steps left", function()
	local run = t.run({ state = { steps = { { text = "read", status = "done" }, { text = "fix", status = "pending" } } } })
	local started = run:start({ input = "go on" })
	t.equal(string.find(started.instructions, "todo_write", 1, true) ~= nil, true, started.instructions)
	t.equal(#run:view().band.children, 2)
end)

t.case("steps are open over the composer while any is left", function()
	local run = t.run({ id = "r1" })
	run:tool("todo_write", {
		steps = {
			{ text = "Profile startup", status = "done" },
			{ text = "Check launch overhead", status = "in_progress" },
			{ text = "Rank options", status = "pending" },
		},
	}, "c1")
	local view = run:view()
	away(view.calls.c1)
	local band = view.band
	t.equal({ band.piece, band.small, band.open, band.title }, { "section", true, true, "" })
	t.equal(band.lead[1], heiko.ui.pips({ "good", "warn", "neutral" }))
	t.equal({ band.lead[2].text, band.lead[3].text }, { "2 of 3", "Check launch overhead" })
	t.equal(#band.children, 3)
end)

t.case("steps all done stay over the composer until the next message", function()
	local run = t.run({ id = "r1" })
	local done = { { text = "read", status = "done" }, { text = "patch", status = "done" } }
	run:tool("todo_write", { steps = { { text = "read", status = "done" }, { text = "patch", status = "in_progress" } } }, "c1")
	run:tool("todo_write", { steps = done }, "c2")
	local view = run:view()
	t.equal({ view.band.lead[2].text, view.band.lead[3].text }, { "2 of 2", "all done" })
	t.equal(view.band.lead[1], heiko.ui.pips({ "good", "good" }))
	t.equal(view.doing, nil)
	away(view.calls.c1)
	away(view.calls.c2)
	-- The next message clears the band.
	run:start({ input = "thanks" })
	t.equal(run:view().band, nil)
end)

-- The steps' call says how far the list is, should a view leave it a line.
t.case("a steps call's step says how far its list is", function()
	local run = t.run({ id = "r1" })
	local args = { steps = { { text = "Read", status = "done" }, { text = "Fix", status = "in_progress" } } }
	local counted = run:tool("todo_write", args, "c1")
	t.equal(run:step("todo_write", args, counted), { receipt = { heiko.ui.receipt.measure("1 of 2 done") } })
end)

-- The band's lines that are steps, and the counts of those cut above
-- and below.
local function band_lines(band)
	local shown, above, below = {}, 0, 0
	for _, line in ipairs(band.children) do
		if line.piece == "toned" then
			local n, word = string.match(line.text, "^%+ (%d+) (%a+)$")
			if word == "done" then
				above = tonumber(n)
			else
				below = tonumber(n)
			end
		else
			table.insert(shown, line)
		end
	end
	return shown, above, below
end

t.case("a long list shows five steps from one before the current, with what is cut", function()
	local list = {}
	for n = 1, 8 do
		table.insert(list, { text = "step " .. n, status = n < 5 and "done" or n == 5 and "in_progress" or "pending" })
	end
	local shown, above, below = band_lines(t.run({ state = { steps = list } }):view().band)
	t.equal({ #shown, above, below }, { 5, 3, 0 })
	list[5].status, list[2].status = "pending", "in_progress"
	list[3].status, list[4].status = "pending", "pending"
	shown, above, below = band_lines(t.run({ state = { steps = list } }):view().band)
	t.equal({ #shown, above, below }, { 5, 0, 3 })
end)

-- Any list of steps: the band shows at most five, the one it is on among
-- them, and what it cuts adds up to the whole list.
t.property("the band shows at most five steps, the current one among them", function(draw)
	local count = draw(g.integers({ min = 1, max = 12 }))
	local on = draw(g.integers({ min = 0, max = count }))
	local list = {}
	for n = 1, count do
		table.insert(list, { text = "step " .. n, status = n < on and "done" or n == on and "in_progress" or "pending" })
	end
	local shown, above, below = band_lines(t.run({ state = { steps = list } }):view().band)
	t.equal(#shown <= 5, true, "at most five")
	t.equal(above + #shown + below, count, "adds up")
	local current = on == 0 and 1 or on
	t.equal(current > above and current <= above + #shown, true, "current shown")
end, { cases = 200 })

-- The demo's chat checklist over the composer.
t.fixture("note", function()
	local run = t.run({ id = "demo" })
	run:tool("todo_write", {
		steps = {
			{ text = "Find where the loop reads the header", status = "done" },
			{ text = "Pass the parsed header to the retry policy", status = "in_progress" },
			{ text = "Cap the wait at the policy's longest delay", status = "pending" },
			{ text = "Add tests against the fake server", status = "pending" },
		},
	}, "call_todo_3")
	return { state = run.state, view = run:view() }
end)

t.machine("todo lifecycle preserves at-most-one in_progress and band open/clear invariants", {
	init = function()
		return { run = t.run({ id = "r1" }), seq = 0, running = true }
	end,
	rules = {
		write_steps = function(m, draw)
			m.seq += 1
			local count = draw(g.integers({ min = 1, max = 5 }))
			local in_prog = draw(g.integers({ min = 0, max = count }))
			local steps = {}
			for i = 1, count do
				local status = i == in_prog and "in_progress" or draw(g.sampled_from({ "done", "pending" }))
				table.insert(steps, { text = "Step " .. m.seq .. "." .. i, status = status })
			end
			m.run:tool("todo_write", { steps = steps }, "c" .. m.seq)
			m.running = true
		end,
		run_end = function(m)
			m.run:run_end({ stop = "Stop", turns = 1, cost = 0 })
			m.running = false
		end,
		start = function(m)
			m.run:start({ input = "continue" })
			m.running = true
		end,
	},
	invariant = function(m)
		local steps = m.run.state.steps or {}
		local in_prog_count = 0
		local all_done = #steps > 0
		for _, s in ipairs(steps) do
			if s.status == "in_progress" then
				in_prog_count += 1
			end
			if s.status ~= "done" then
				all_done = false
			end
		end
		t.equal(in_prog_count <= 1, true, "at most one step is in_progress")
		local band = m.run:view().band
		if #steps == 0 then
			t.equal(band, nil, "no band when empty")
		elseif not m.running and all_done then
			t.equal(band, nil, "cleared on run_end when all done")
		elseif not m.running then
			t.equal(band ~= nil and band.open == false, true, "collapsed on run_end when incomplete")
		else
			t.equal(band ~= nil and band.open == true, true, "open while running")
		end
	end,
	steps = 20,
}, { cases = 40 })
