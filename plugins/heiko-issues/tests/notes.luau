-- The calls about an issue a run files are steps in its chat (ADR
-- 0060), each with the issue's id, the last with the undo.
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

t.case("an issue filed and claimed is a step a call with its id, the undo on the last", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "Identify startup improvements" }, "c1").issue.id
	local label, undo = step(run:view().calls.c1)
	t.equal(label, id)
	t.equal(undo.label, "undo")
	t.equal(undo.args, { forget = id })

	run:tool("issue_claim", { id = id }, "c2")
	local calls = run:view().calls
	label, undo = step(calls.c1)
	t.equal({ label, undo }, { id, nil })
	label, undo = step(calls.c2)
	t.equal(label, id)
	t.equal(undo.args, { forget = id })
end)

t.case("closing the issue moves the undo to its step, and the undo reopens it", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }, "c1").issue.id
	run:tool("issue_claim", { id = id }, "c2")
	run:tool("issue_close", { id = id, reason = "fixed" }, "c3")
	local calls = run:view().calls
	t.equal({ step(calls.c1) }, { id })
	t.equal({ step(calls.c2) }, { id })
	local label, undo = step(calls.c3)
	t.equal(label, id)
	t.equal(undo.args.restore.status, "in_progress")
	run:action("undo", undo.args)
	label, undo = step(run:view().calls.c3)
	t.equal({ label, undo }, { id .. " · undone", nil })
	t.equal(run:tool("issue_show", { id = id }).issue.status ~= "closed", true)
end)

t.case("each issue filed has its own id and undo", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "a" }, "c1").issue.id
	local b = run:tool("issue_create", { title = "b" }, "c2").issue.id
	run:tool("issue_claim", { id = a }, "c3")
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
	run:tool("issue_claim", { id = id }, "c1")
	run:tool("issue_close", { id = id, reason = "done" }, "c3")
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

-- The demo's chat: an issue filed and claimed, as two steps with its
-- id, and the claimed issue over the composer.
t.fixture("note", function()
	local run = t.run({ id = "demo" })
	local id = run:tool("issue_create", { title = "Honor retry-after on 429 and 503" }, "call_todo_1").issue.id
	run:tool("issue_claim", { id = id }, "call_todo_2")
	return { state = run.state, view = run:view() }
end)
