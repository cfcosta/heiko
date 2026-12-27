-- Policy for delivery, event rendering and agent messages.
local heiko = require("heiko")
local delivery = require("delivery")
local batch = require("batch")

return heiko.plugin({
	fills = { "heiko.agent-policy" },

	agent_policy = {
		decide_delivery = delivery.decide,
		format_batch = batch.format_batch,
		hops_of = function(input)
			return batch.hops_of(tostring((input and input.input) or ""))
		end,
	},
})
