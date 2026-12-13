-- heiko-agents-policy: fills `heiko.agent-policy` with pure orchestration
-- policy for autonomous agents (ADR 0037, ADR 0070): schedules, self-scheduled
-- plan validation, coalescing/daily-cap delivery gating, event batch
-- formatting, and ping-pong hop guards.
local heiko = require("heiko")
local schedule = require("schedule")
local delivery = require("delivery")
local batch = require("batch")

return heiko.plugin({
	fills = { "heiko.agent-policy" },

	agent_policy = {
		next_due = schedule.next_due,
		validate_plan = schedule.validate_plan,
		decide_delivery = delivery.decide,
		format_batch = batch.format_batch,
		hops_of = function(input)
			return batch.hops_of(tostring((input and input.input) or ""))
		end,
	},
})
