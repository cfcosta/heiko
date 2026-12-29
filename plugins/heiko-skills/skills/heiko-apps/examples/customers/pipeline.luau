local ui = require("heiko").ui
local customers = require("customers")

return function(data, pipeline, total)
	local columns = {}
	for index, stage in customers.stages do
		local group = pipeline[stage]
		local rows, pager = customers.slice(data, stage, group.entries, 3)
		local lane = {
			ui.heading(stage .. " · " .. #group.entries),
			ui.text(customers.money(group.total)),
		}
		for _, record in rows do
			local card = { customers.open(record, "Pipeline"), ui.text(customers.money(record.value)) }
			local function move(label, to)
				return ui.button(label, "move", { id = record.id, stage = to }, "ghost")
			end
			local nextStage = customers.stages[index + 1]
			if nextStage then table.insert(card, move("Move to " .. nextStage, nextStage)) end
			if index > 1 then table.insert(card, move("Back to " .. customers.stages[index - 1], customers.stages[index - 1])) end
			table.insert(lane, ui.card(card))
		end
		if pager then table.insert(lane, pager) end
		table.insert(columns, ui.stack(lane))
	end
	return ui.stack({ ui.heading(customers.money(total) .. " in open deals"), ui.row(columns) })
end
