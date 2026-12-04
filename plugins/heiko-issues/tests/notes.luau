-- The calls about an issue a run files are steps in its chat (ADR
-- 0060), each with the issue's id, the last with the undo: the filing,
-- and each move the run then proposes for it.
local heiko = require("heiko")
local t = heiko.test

-- A step's receipt, and its undo when it has one.
local function step(call)
	t.equal(call.line, nil)
	t.equal(call.body, nil)
	local undo = call.action
	if undo == false then
		undo = nil
	end
	return call.receipt[1].text, undo
end

t.case("an issue filed and proposed is a step a call with its id, the undo on the last", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "Identify startup improvements" }, "c1").issue.id
	local label, undo = step(run:view().calls.c1)
	t.equal(label, id)
	t.equal(undo.label, "undo")
	t.equal(undo.args, { forget = id })

	run:tool("issue_propose", { id = id, to = "blocked", reason = "the profiler's report" }, "c2")
	local calls = run:view().calls
	label, undo = step(calls.c1)
	t.equal({ label, undo }, { id, nil })
	label, undo = step(calls.c2)
	t.equal(label, id)
	t.equal(undo.args, { forget = id })
end)

t.case("a proposal that made no move is no step of the issue's", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }, "c1").issue.id
	local said = run:tool("issue_propose", { id = id, to = "blocked", reason = "the vendor" }, "c2")
	local moves = run:project_data().issues.moves
	run:action(moves[1].confirm.action, moves[1].confirm.args)
	-- In Blocked already: nothing is asked, and the call keeps its line.
	said = run:tool("issue_propose", { id = id, to = "blocked", reason = "the vendor" }, "c3")
	t.equal(said.move, nil)
	local calls = run:view().calls
	t.equal(calls.c3, nil)
	local label, undo = step(calls.c2)
	t.equal({ label, undo.args }, { id, { forget = id } })
end)

t.case("each issue filed has its own id and undo", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "a" }, "c1").issue.id
	local b = run:tool("issue_create", { title = "b" }, "c2").issue.id
	run:tool("issue_propose", { id = a, to = "in_review" }, "c3")
	local calls = run:view().calls
	t.equal({ step(calls.c1) }, { a })
	local label, undo = step(calls.c2)
	t.equal({ label, undo.args }, { b, { forget = b } })
	label, undo = step(calls.c3)
	t.equal({ label, undo.args }, { a, { forget = a } })
end)

t.case("calls about an issue the run did not file keep their lines", function()
	local shared = {}
	local id = t.run({ id = "r0", store = shared }):tool("issue_create", { title = "old" }, "c0").issue.id
	local run = t.run({ id = "r1", store = shared })
	run:tool("issue_propose", { id = id, to = "in_review" }, "c1")
	run:tool("issue_propose", { id = id, to = "done", reason = "done" }, "c3")
	t.equal(run:view().calls, nil)
end)

t.case("reads and other changes of a noted issue keep their own lines", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }, "c1").issue.id
	run:tool("issue_show", { id = id }, "c2")
	run:tool("issue_comment", { id = id, text = "seen" }, "c3")
	run:tool("issue_update", { id = id, title = "fix it well" }, "c4")
	local calls = run:view().calls
	t.equal(calls.c2, nil)
	t.equal(calls.c3, nil)
	t.equal(calls.c4, nil)
	local label, undo = step(calls.c1)
	t.equal({ label, undo.args }, { id, { forget = id } })
end)

t.case("undoing the filing says so on its step, with nothing left to undo", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }, "c1").issue.id
	run:action("undo", { forget = id })
	local label, undo = step(run:view().calls.c1)
	t.equal({ label, undo }, { id .. " · undone", nil })
	t.equal(#run:tool("issue_list", {}).issues, 0)
end)

t.case("a change's step shows what it did, with an undo of its fields", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }, "c1").issue.id
	local result = run:tool("issue_update", { id = id, priority = "P0" }, "c2")
	local drawn = run:step("issue_update", { id = id, priority = "P0" }, result)
	t.equal(drawn.subject, "fix it")
	t.equal(drawn.receipt[1].text, id .. ": P2 to P0")
	t.equal(drawn.action.args.restore.priority, 2)
	-- A proposal's step says what was asked, and has nothing to undo:
	-- the person answers it.
	result = run:tool("issue_propose", { id = id, to = "in_review" }, "c3")
	drawn = run:step("issue_propose", { id = id, to = "in_review" }, result)
	t.equal(drawn.receipt[1].text, "asked to move " .. id .. " to In review")
	t.equal(drawn.action, nil)
	-- A read's step lists what it found, each with the column it shows in.
	local listed = run:step("issue_list", {}, run:tool("issue_list", {}))
	t.equal(#listed.receipt, 1)
	t.contains(json.encode(listed.body), '"Ready"')
end)

-- The demo's main chat, which works on no issue: it files what it found
-- on the way and asks that it wait on an issue the person saved: two
-- steps with the new issue's id, and no issue over the composer.
t.fixture("note", function()
	local run = t.run({ id = "demo" })
	run:action("save", { text = "Honor retry-after on 429 and 503" })
	local saved = run:project_data().issues.issues[1].id
	local found = run:tool("issue_create", { title = "Log malformed headers once per run" }, "call_todo_1").issue.id
	run:tool("issue_propose", { id = found, to = "blocked", reason = saved }, "call_todo_2")
	t.equal(run:view().band, nil, "the main chat has no issue over its composer")
	return { state = run.state, view = run:view() }
end)
