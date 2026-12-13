-- Shared test harness helpers and fixture builders for heiko-constitution tests.
-- Not required by src/plugin.luau, so it is never loaded at runtime.
local H = {}

function H.rule(id, text, on, review, block)
	return { id = id, text = text, on = on, review = review, block = block }
end

function H.constitution(list, on_error, max_holds)
	return {
		on_error = on_error or "allow",
		max_holds = if max_holds == nil then 3 else max_holds,
		rules = list or {},
	}
end

-- A fake decider scoring each question with `score` (a number, default 0.1, or
-- a function `(request, n) -> number | string` that throws if it returns a
-- string), keeping each request in `asked`.
function H.decide(score, cost)
	local asked = {}
	local fee = if cost == nil then 0.001 else cost
	return {
		ask = function(request)
			table.insert(asked, request)
			local p = if type(score) == "function" then score(request, #asked) else (score or 0.1)
			if type(p) == "string" then
				error(p, 0)
			end
			local answers = {}
			for id in pairs(request.questions) do
				answers[id] = { probability = p }
			end
			return answers, fee
		end,
	}, asked
end

-- Review-queue items in `store`, sorted by key.
function H.review_items(store)
	local keys = {}
	for key in pairs(store) do
		if string.sub(key, 1, 7) == "review/" then
			table.insert(keys, key)
		end
	end
	table.sort(keys)
	local items = {}
	for _, key in ipairs(keys) do
		table.insert(items, store[key])
	end
	return items
end

function H.has(text, part)
	return string.find(text, part, 1, true) ~= nil
end

function H.said(tree)
	return json.encode(tree)
end

-- Opens the editor, writes `text` (when given), and toggles `place` (when given).
function H.draft_rule(run, text, place)
	run:action("open", {})
	if text ~= nil then
		run:action("write", { text = text })
	end
	if place ~= nil then
		run:action("place", { place = place })
	end
end

return H
