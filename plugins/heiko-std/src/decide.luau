-- `heiko.decide`: the decider asked, awaited, with a failure as a value. Only a
-- hook may call these, in a plugin whose `uses` has `decide`.

return function(heiko)
local decide = {}
heiko.decide = decide

-- Whether `p` is a finite probability in `[0, 1]` (rejecting `NaN`, `inf`, and
-- non-numbers).
function decide.valid_p(p)
	return type(p) == "number" and p == p and p >= 0 and p <= 1
end

-- Asks the decider `request` (`{ state, questions }`, each question saying its
-- `kind`): its answers by question, and what it cost; or nil and why.
-- It awaits: the model may have changed when it returns.
function decide.ask(request)
	local ok, answers, cost = pcall(heiko.await, heiko.cmd.decide.ask(request))
	if not ok then
		return nil, tostring(answers)
	end
	if type(answers) ~= "table" then
		return nil, "The decider gave no answer"
	end
	return answers, type(cost) == "number" and cost or 0
end

-- [`decide.ask`] for questions answered with a probability: the
-- probability of each of `ids`, in their order, and what it cost; or nil
-- and why, when the decider failed, left one out, or answered out of range.
function decide.scores(request, ids)
	local answers, cost = decide.ask(request)
	if answers == nil then
		return nil, cost
	end
	local scores = array({})
	for at, id in ipairs(ids) do
		local answer = answers[id]
		if type(answer) ~= "table" or type(answer.probability) ~= "number" then
			return nil, "The decider gave no answer to " .. tostring(id)
		end
		if not decide.valid_p(answer.probability) then
			return nil, "The decider gave an out-of-range answer to " .. tostring(id)
		end
		scores[at] = answer.probability
	end
	return scores, cost
end

-- Batches a list of `{ request, ids }` entries in parallel via `heiko.all`,
-- returning an array of `{ scores, cost, error }` in the same order.
-- Preserves `cost` even when an answer is missing or out of range.
function decide.scores_all(items)
	local cmds = array({})
	for _, item in ipairs(items or {}) do
		table.insert(cmds, heiko.cmd.decide.ask(item.request))
	end
	if #cmds == 0 then
		return array({})
	end
	local replies = heiko.all(cmds)
	local out = array({})
	for i, reply in ipairs(replies) do
		if not reply.ok then
			out[i] = { scores = nil, cost = 0, error = tostring(reply.error) }
		else
			local vals = reply.values or {}
			local answers, raw_cost = vals[1], vals[2]
			local cost = type(raw_cost) == "number" and raw_cost or 0
			if type(answers) ~= "table" then
				out[i] = { scores = nil, cost = cost, error = "The decider gave no answer" }
			else
				local scores = array({})
				local err = nil
				for at, id in ipairs(items[i].ids or {}) do
					local ans = answers[id]
					if type(ans) ~= "table" or type(ans.probability) ~= "number" then
						err = "The decider gave no answer to " .. tostring(id)
						break
					end
					if not decide.valid_p(ans.probability) then
						err = "The decider gave an out-of-range answer to " .. tostring(id)
						break
					end
					scores[at] = ans.probability
				end
				if err ~= nil then
					out[i] = { scores = nil, cost = cost, error = err }
				else
					out[i] = {
						scores = scores,
						cost = cost,
						error = nil,
					}
				end
			end
		end
	end
	return out
end

end
