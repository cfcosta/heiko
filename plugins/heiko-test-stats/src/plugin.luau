-- heiko-test-stats: reads ended `exec_command` outputs for test summaries
-- (nextest, cargo test, pytest, vitest/jest, go test) and exposes them on
-- `CARD_STAT` for the branch compare screen, worded so the two read as
-- one line where the run is ready to land: `52 of 52` `tests passed`.
local heiko = require("heiko")
local parse = require("parse")

local MAX_KEPT = 256

return heiko.plugin({
	after_tool_result = function(call, model)
		if call.name ~= "exec_command" or type(call.id) ~= "string" or call.id == "" then
			return
		end
		local stat = parse.parse(call.text)
		if stat == nil then
			return
		end
		model.order = model.order or array({})
		model.stats = model.stats or {}
		if model.stats[call.id] == nil then
			table.insert(model.order, call.id)
		end
		model.stats[call.id] = stat
		while #model.order > MAX_KEPT do
			local oldest = table.remove(model.order, 1)
			model.stats[oldest] = nil
		end
	end,

	view = function(state)
		if type(state.stats) ~= "table" or next(state.stats) == nil then
			return {}
		end
		local calls = {}
		for id, stat in pairs(state.stats) do
			calls[id] = {
				stat = {
					name = "tests passed",
					state = tostring(stat.passed) .. " of " .. tostring(stat.total),
					tone = stat.passed == stat.total and "neutral" or "bad",
				},
			}
		end
		return { calls = calls }
	end,
})
