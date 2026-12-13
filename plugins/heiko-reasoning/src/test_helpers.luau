-- Shared test harness helpers and fake decider builders for heiko-reasoning tests.
-- Not required by src/plugin.luau, so it is never loaded at runtime.
local heiko = require("heiko")

local H = {}
H.EFFORTS = { "low", "medium", "high" }

function H.probs(probabilities)
	local p = {}
	for n, value in ipairs(probabilities) do
		p[tostring(n - 1)] = value
	end
	return p
end

function H.decide(probabilities, confidence, opts)
	local lease = type(opts) == "table" and opts.lease or nil
	local cost_fn = type(opts) == "table" and opts.cost or nil
	local asked = {}
	return {
		ask = function(request)
			table.insert(asked, request)
			local answers = { effort = { score = 0, confidence = confidence, probabilities = H.probs(probabilities) } }
			if request.questions.lease then
				answers.lease = { choice = lease or "tool_chain", confidence = 1, probabilities = {} }
			end
			return answers, if type(cost_fn) == "function" then cost_fn(request) else (cost_fn or 0.001)
		end,
	}, asked
end

function H.run(spec)
	return heiko.test.run({
		id = spec.id or "r1",
		settings = spec.settings or { redecide = false, threshold = 0.7 },
		state = spec.state,
		decide = spec.decide,
		transcript = spec.transcript,
	})
end

function H.starting(spec)
	return {
		input = spec.input or "fix the flaky test",
		instructions = spec.instructions or "You are a careful coding agent.",
		model = spec.model or "m",
		efforts = spec.efforts or H.EFFORTS,
		effort = spec.effort,
		prefix_tokens = if spec.prefix ~= nil then spec.prefix else 100,
	}
end

function H.finish(r, text, turns)
	r:run_end({ stop = "Stop", turns = turns or 1, cost = 0, text = text or "Done." })
end

return H
