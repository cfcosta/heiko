local ui = require("heiko").ui
local customers = require("customers")

return function(data, pipeline, total)
	local columns = {}
	local series = {}
	for index, stage in customers.stages do
		local group = pipeline[stage]
		local rows, pager = customers.slice(data, stage, group.entries, 3)
		local cards = array({})
		for _, record in rows do
			local card = { customers.open(record, "Pipeline"), ui.text(customers.money(record.value)) }
			local function move(label, to)
				return ui.button(label, "move", { id = record.id, stage = to }, "ghost")
			end
			local nextStage = customers.stages[index + 1]
			if nextStage then table.insert(card, move("Move to " .. nextStage, nextStage)) end
			if index > 1 then table.insert(card, move("Back to " .. customers.stages[index - 1], customers.stages[index - 1])) end
			table.insert(cards, ui.card(card, { record = customers.key(record) }))
		end
		if pager then table.insert(cards, pager) end
		table.insert(columns, {
			title = stage,
			badge = tostring(#group.entries) .. " · " .. customers.money(group.total),
			items = cards,
		})
		table.insert(series, {
			label = stage,
			value = group.total / 100,
			tone = if stage == "Won" then "good" elseif stage == "Proposal" then "info" else "neutral",
		})
	end
	return ui.stack({
		ui.heading(customers.money(total) .. " in open deals"),
		ui.board(columns),
		ui.chart("horizontal_bar", series, { title = "Pipeline value by stage", unit = "USD" }),
	})
end
