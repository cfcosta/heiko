local ui = require("heiko").ui
local customers = require("customers")

return function(data, records, today)
	if #records == 0 then return ui.empty("You’re caught up. No follow-ups due today.") end
	local items = { ui.heading("Due by " .. today .. " · " .. #records) }
	local overdue = 0
	for _, record in records do
		if record.date < today then overdue += 1 end
	end
	if overdue > 0 then
		local noun = if overdue == 1 then "follow-up is" else "follow-ups are"
		table.insert(items, ui.alert("warn", tostring(overdue) .. " " .. noun .. " past due.", "Overdue follow-ups"))
	end
	local rows, pager = customers.slice(data, "Follow-ups", records, 6)
	local entries = {}
	for _, record in rows do
		local when = if record.date == today then "Today" else record.date
		local detail = if record.note ~= "" then record.note else record.contact
		table.insert(entries, {
			date = when,
			title = record.company,
			detail = if detail ~= "" then detail else nil,
			badge = record.stage,
			tone = if record.date < today then "warn" else "info",
			record = customers.key(record),
			children = {
				ui.row({
					customers.open(record, "Follow-ups"),
					ui.button("Mark done", "done", { id = record.id }),
				}),
			},
		})
	end
	table.insert(items, ui.timeline(entries))
	if pager then table.insert(items, pager) end
	return ui.stack(items)
end
