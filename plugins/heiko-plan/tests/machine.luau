-- The plan's lifecycle as a machine, on hegel: every event from every
-- state, in any order, keeps the states in shape, and calls are free
-- exactly when plan first is off or the latest version is the one the
-- person approved. A model of its own says which that is: an approval
-- binds to the version it names, and any new version, the agent's or the
-- person's, needs its own.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local plan = require("plan")

local machine = plan.machine

t.machine_of("an approval holds only for the latest version it names", machine, {
	events = {
		start = g.records({ task = g.optional(g.from_regex("[a-z ]{1,12}")) }),
		propose = g.records({
			text = g.from_regex("[a-z0-9 ]{1,16}"),
			by = g.sampled_from({ "agent", "you" }),
			at = g.integers({ min = 0, max = 2000000000 }),
		}),
		-- Versions past the latest and before it: stale and future clicks.
		approve = g.records({ version = g.integers({ min = 0, max = 3 }) }),
	},
	-- Approvals often, so many cases reach an approved plan and go on from it.
	weights = { approve = 4, propose = 2, start = 2, stop = 1 },
	init = function()
		return { on = false, latest = 0, approved = nil }
	end,
	event = function(model, e, after)
		if e.event == "start" then
			model.on = true
		elseif e.event == "stop" then
			model.on, model.latest, model.approved = false, 0, nil
		elseif e.event == "propose" and model.on then
			model.latest += 1
			model.approved = nil
		elseif e.event == "approve" and model.on and model.latest > 0 and e.version == model.latest then
			model.approved = model.latest
		end
		t.equal(plan.on(after), model.on, "on after " .. e.event)
	end,
	invariant = function(state, model)
		local latest = plan.latest(state)
		t.equal(latest and latest.n or 0, model.latest, "the latest version's number")
		t.equal(plan.free(state), not model.on or (model.approved ~= nil and model.approved == model.latest), "calls are free")
		t.equal(#(state.versions or {}) <= plan.KEPT, true, "at most KEPT versions")
		if state.state == "approved" then
			t.equal(state.approved, model.approved, "the version approved")
		end
		-- Versions are numbered in order, one apart.
		local versions = state.versions or {}
		for at = 2, #versions do
			t.equal(versions[at].n, versions[at - 1].n + 1, "versions one apart")
		end
	end,
})

-- Calls of each kind while the plan waits, then once approved.
t.property("only reading, searching and asking run before the approval", function(draw)
	local kind = draw(g.optional(g.sampled_from({ "look", "search", "change", "run", "reach", "people" })))
	local name = draw(g.sampled_from({ "edit", "write", "exec_command", "read", "grep", "http", "mystery" }))
	local state = plan.machine:step(plan.machine.initial, { event = "start" })
	local proposed = draw(g.booleans())
	if proposed then
		state = plan.machine:step(state, { event = "propose", text = "do it", by = "agent", at = 0 })
	end
	local free = kind == "look" or kind == "search" or kind == "people"
	t.equal(plan.refusal(state, name, kind) == nil, free, "refused unless it only looks")
	t.equal(plan.refusal(state, plan.TOOL, kind), nil, "proposing is never refused")
	if proposed then
		state = plan.machine:step(state, { event = "approve", version = 1 })
		t.equal(plan.refusal(state, name, kind), nil, "free once approved")
	end
end)

-- The exact case the binding is for: the person approves v1 from a
-- banner drawn before the agent proposed v2.
t.case("an Approve drawn for an older version approves nothing", function()
	local state = plan.machine:step(plan.machine.initial, { event = "start" })
	state = plan.machine:step(state, { event = "propose", text = "one", by = "agent", at = 1 })
	state = plan.machine:step(state, { event = "propose", text = "two", by = "agent", at = 2 })
	state = plan.machine:step(state, { event = "approve", version = 1 })
	t.equal(state.state, "proposed")
	t.equal(plan.free(state), false)
	state = plan.machine:step(state, { event = "approve", version = 2 })
	t.equal(state.state, "approved")
	t.equal(state.approved, 2)
end)

t.case("a version after the approval needs its own", function()
	local state = plan.machine:step(plan.machine.initial, { event = "start" })
	state = plan.machine:step(state, { event = "propose", text = "one", by = "agent", at = 1 })
	state = plan.machine:step(state, { event = "approve", version = 1 })
	t.equal(plan.free(state), true)
	state = plan.machine:step(state, { event = "propose", text = "one, edited", by = "you", at = 2 })
	t.equal(state.state, "proposed")
	t.equal(plan.free(state), false)
	t.equal(plan.latest(state).by, "you")
end)

t.case("old versions go past KEPT, and numbers go on", function()
	local state = plan.machine:step(plan.machine.initial, { event = "start" })
	for n = 1, plan.KEPT + 3 do
		state = plan.machine:step(state, { event = "propose", text = "v" .. n, by = "agent", at = n })
	end
	t.equal(#state.versions, plan.KEPT)
	t.equal(state.versions[1].n, 4)
	t.equal(plan.latest(state).n, plan.KEPT + 3)
	t.equal(plan.version(state, 1), nil)
end)

t.case("the command reads back its task", function()
	t.equal(plan.parse("/plan fix the retry loop"), "fix the retry loop")
	t.equal(plan.parse("  /plan  "), "")
	t.equal(plan.parse("/planet"), nil)
	t.equal(plan.parse("fix it"), nil)
	t.equal(plan.parse(nil), nil)
end)

t.case("a plan's text is checked", function()
	t.equal(plan.text("  1. read\n2. fix  "), "1. read\n2. fix")
	local none, why = plan.text("   ")
	t.equal(none, nil)
	t.contains(why, "steps")
	local long = plan.text(string.rep("x", plan.MAX_CHARS + 1))
	t.equal(long, nil)
end)
