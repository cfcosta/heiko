-- The plans the demo shows, as the plugin leaves and draws them.
local heiko = require("heiko")
local t = heiko.test
local plan = require("plan")

local TASK = "Honor retry-after on 429s"

local V1 = [[1. Read how `RetryPolicy::delay` picks the next wait.
2. Parse `retry-after` as seconds or an HTTP date.
3. Take the smaller of it and `max_delay`.
4. Add a test for each form of the header, and one past the cap.]]

local V2 = V1 .. "\n5. Log a malformed header once per run, not once per retry."

-- A run on `/plan`, its proposals and the person's answers, by `steps`:
-- the state it leaves, and the view drawn from it.
local function plan_run(steps)
	local r = t.run({ id = "demo", now = "2026-12-11T10:00:00Z" })
	r:start({ input = plan.COMMAND .. " " .. TASK })
	for _, step in ipairs(steps) do
		if step.propose then
			r:tool(plan.TOOL, { plan = step.propose })
		elseif step.edit then
			r:action("edit", {})
			r:action("save", { drafts = { [plan.EDITOR] = step.edit } })
		elseif step.approve then
			r:action("approve", { version = step.approve })
		elseif step.editing then
			r:action("edit", {})
		end
	end
	return { state = r.state, view = r:view() }
end

t.fixture("drafting", function()
	return plan_run({})
end)

t.fixture("proposed", function()
	return plan_run({ { propose = V1 } })
end)

t.fixture("edited", function()
	return plan_run({ { propose = V1 }, { edit = V2 } })
end)

t.fixture("editing", function()
	return plan_run({ { propose = V1 }, { editing = true } })
end)

t.fixture("approved", function()
	return plan_run({ { propose = V1 }, { edit = V2 }, { approve = 2 } })
end)
