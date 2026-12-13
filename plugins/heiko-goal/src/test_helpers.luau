-- Shared test harness helpers and fixture builders for heiko-goal tests.
-- Pure Luau with no top-level `heiko.test` access so non-test plugin loaders
-- can also load `src/` cleanly.
local heiko = require("heiko")

local H = {}

-- A decider answering each check from `source` (a number, a list of
-- probabilities clamping at its last entry, or `function(request) -> p`),
-- recording every request in `asked`.
function H.decide(source, cost)
	local asked = {}
	local fake = {
		ask = function(request)
			table.insert(asked, request)
			local p
			if type(source) == "function" then
				p = source(request)
			elseif type(source) == "table" then
				p = source[math.min(#asked, #source)]
			else
				p = source
			end
			return { met = { probability = p } }, cost or 0
		end,
	}
	return fake, asked
end

function H.stopping(r, turn, tokens, text)
	local answer = text or "done"
	r:turn_end({ turn = turn, text = answer, calls = array({}), cost = 0, tokens = tokens or 0 })
	return r:before_stop({ text = answer, turn = turn, reason = "stop" })
end

-- A demo run on `command` that stops after each of `turns` with `answers`,
-- then ends.
function H.goal_run(command, answers, turns)
	local r = heiko.test.run({ id = "demo", decide = H.decide(answers) })
	r:start({ input = command })
	for _, turn in ipairs(turns) do
		H.stopping(r, turn, 120000)
	end
	r:run_end({ stop = "Stop", turns = 0, cost = 0, text = "done" })
	return r
end

return H
