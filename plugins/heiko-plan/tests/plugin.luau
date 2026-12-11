-- heiko-plan in a run: `/plan` turns it on, the gate refuses what waits
-- for the approval, the model's proposal and the person's answers move
-- the plan, and the view says where it stands.
local heiko = require("heiko")
local t = heiko.test
local plan = require("plan")

local EDIT = { id = "c-edit", name = "edit", kind = "change", args = { path = "src/retry.rs" } }
local READ = { id = "c-read", name = "read", kind = "look", args = { path = "src/retry.rs" } }

-- A run that started on `/plan <task>`.
local function planning(spec)
	local r = t.run(spec or {})
	r:start({ input = "/plan Honor retry-after on 429s" })
	return r
end

t.case("/plan turns plan first on and gives the model the task", function()
	local r = t.run({})
	local started = r:start({ input = "/plan Honor retry-after on 429s" })
	t.equal(r.state.plan.state, "drafting")
	t.equal(r.state.plan.task, "Honor retry-after on 429s")
	t.equal(started, heiko.start({ input = plan.start_input("Honor retry-after on 429s"), instructions = plan.INSTRUCTIONS }))
	-- Each later turn is told again, in the same words.
	t.equal(r:start({ input = "go on" }), heiko.start({ instructions = plan.INSTRUCTIONS }))
end)

t.case("a run without /plan is left alone", function()
	local r = t.run({})
	t.equal(r:start({ input = "fix it" }), nil)
	t.equal(r:before_tool(EDIT), nil)
	t.equal(r:view(), {})
	t.errors(function()
		r:tool(plan.TOOL, { plan = "1. fix" })
	end, "off")
end)

t.case("changes wait for an approved plan; reading does not", function()
	local r = planning()
	t.equal(r:before_tool(READ), nil)
	t.equal(r:before_tool(EDIT).decision, "block")
	t.contains(r:before_tool(EDIT).reason, plan.TOOL)
	r:tool(plan.TOOL, { plan = "1. Parse the header\n2. Cap it at max_delay" })
	t.contains(r:before_tool(EDIT).reason, "plan v1")
	-- A tool no one gave a kind to waits too.
	t.equal(r:before_tool({ id = "c-x", name = "mystery", args = {} }).decision, "block")
	r:action("approve", { version = 1 })
	t.equal(r:before_tool(EDIT), nil)
	t.equal(r.state.plan.approved, 1)
end)

t.case("approving sends the run on with the approved text", function()
	local done = planning()
	done:tool(plan.TOOL, { plan = "1. Parse the header" })
	done:action("approve", { version = 1 })
	t.equal(done.interfaces[#done.interfaces], {
		action = "send",
		args = { text = plan.approved_input(plan.latest(done.state.plan)) },
	})
	local live = planning({ live = true })
	live:tool(plan.TOOL, { plan = "1. Parse the header" })
	live:action("approve", { version = 1 })
	t.equal(live.interfaces[#live.interfaces].action, "steer")
end)

t.case("a stale Approve approves nothing and says why", function()
	local r = planning()
	r:tool(plan.TOOL, { plan = "1. first" })
	r:tool(plan.TOOL, { plan = "1. second" })
	r:action("approve", { version = 1 })
	t.equal(r.state.plan.state, "proposed")
	t.equal(r.interfaces[#r.interfaces].action, "alert")
	t.equal(r:before_tool(EDIT).decision, "block")
end)

t.case("the person's edit is a new version that needs approving", function()
	local r = planning()
	r:tool(plan.TOOL, { plan = "1. Parse the header" })
	r:action("approve", { version = 1 })
	t.equal(r:before_tool(EDIT), nil)
	r:action("edit", {})
	t.equal(r.state.editing, true)
	t.equal(r.interfaces[#r.interfaces], { action = "draft", args = { id = plan.EDITOR, text = "1. Parse the header" } })
	r:action("save", { drafts = { [plan.EDITOR] = "1. Parse the header\n2. Log it once" } })
	t.equal(r.state.editing, nil)
	t.equal(r.state.plan.state, "proposed")
	t.equal(plan.latest(r.state.plan).by, "you")
	t.equal(plan.latest(r.state.plan).n, 2)
	t.equal(r:before_tool(EDIT).decision, "block")
	r:action("approve", { version = 2 })
	t.contains(r.interfaces[#r.interfaces].args.text, "written by the person")
	t.contains(r.interfaces[#r.interfaces].args.text, "Log it once")
end)

t.case("saving the same text, or nothing, makes no version", function()
	local r = planning()
	r:tool(plan.TOOL, { plan = "1. Parse the header" })
	r:action("edit", {})
	r:action("save", { drafts = { [plan.EDITOR] = "  1. Parse the header " } })
	t.equal(plan.latest(r.state.plan).n, 1)
	r:action("edit", {})
	r:action("save", { drafts = { [plan.EDITOR] = "" } })
	t.equal(r.interfaces[#r.interfaces].action, "alert")
	t.equal(r.state.editing, true, "the editor stays open on an empty plan")
	r:action("cancel_edit", {})
	t.equal(r.state.editing, nil)
end)

t.case("turning it off frees the calls", function()
	local r = planning()
	r:action("stop", {})
	t.equal(r:before_tool(EDIT), nil)
	t.equal(r:view(), {})
	t.equal(r:start({ input = "go on" }), nil)
end)

t.case("the command steers a run going on, or sends /plan", function()
	local live = t.run({ live = true })
	live:action("/plan", { text = "Honor retry-after" })
	t.equal(live.state.plan.state, "drafting")
	t.equal(live.interfaces[#live.interfaces], { action = "steer", args = { text = plan.start_input("Honor retry-after") } })
	local done = t.run({})
	done:action("/plan", { text = "Honor retry-after" })
	t.equal(done.interfaces[#done.interfaces], { action = "send", args = { text = "/plan Honor retry-after" } })
end)

t.case("the view: banner, inspector, and the inbox's answer", function()
	local r = planning()
	t.equal(r:view().row.line, "plan first · no plan yet")
	r:tool(plan.TOOL, { plan = "1. Parse the header" })
	local view = r:view()
	t.equal(view.row.waits.answer, {
		label = "Approve v1",
		action = "approve",
		args = { version = 1 },
		said = "You approved plan v1",
	})
	t.equal(t.ui.has_text(view.banner, "Approve v1"), true)
	t.equal(t.ui.has_text(view.inspector, "v1 · by the agent"), true)
	r:action("approve", { version = 1 })
	view = r:view()
	t.equal(view.row.waits, nil)
	t.equal(view.row.line, "plan v1 approved")
	t.equal(t.ui.has_text(view.banner, "Approve v1"), false)
end)

t.case("the step shows the version and the plan", function()
	local r = planning()
	local step = r:step(plan.TOOL, { plan = "1. Parse the header" }, { version = 1, plan = "1. Parse the header" })
	t.equal(step.subject, "v1")
	t.equal(step.receipt, { heiko.ui.receipt.stamp("waits for approval", "warn") })
end)
