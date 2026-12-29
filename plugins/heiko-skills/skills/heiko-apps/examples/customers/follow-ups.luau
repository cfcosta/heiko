local ui = require("heiko").ui
local customers = require("customers")

return function(data, records, today)
	if #records == 0 then return ui.text("You’re caught up. No follow-ups due today.") end
	local items = { ui.heading("Due by " .. today .. " · " .. #records) }
	local rows, pager = customers.slice(data, "Follow-ups", records, 6)
	for _, record in rows do
		local when = if record.date == today then "Today" else record.date
		table.insert(items, ui.card({
			ui.row({ customers.open(record, "Follow-ups"), ui.text(record.contact), ui.badge(when, record.date < today) }),
			ui.text(record.note),
			ui.button("Mark done", "done", { id = record.id }),
		}))
	end
	if pager then table.insert(items, pager) end
	return ui.stack(items)
end
