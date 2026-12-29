local ui = require("heiko").ui
local contacts = require("contacts")
local money = contacts.money
local app = {}

function app.init()
	return { records = array({}), nextId = 1, query = "", offsets = {} }
end

local function editor(data)
	local editing = data.editor
	local record = if editing.id then contacts.find(data, editing.id) else nil
	local cancel = ui.button("Cancel", "cancel", {}, "ghost")
	if editing.removing then
		return ui.card({
			ui.heading("Remove " .. record.company .. "?"),
			ui.text("This also removes the deal and its follow-up."),
			ui.row({ ui.button("Remove customer", "remove"), cancel }),
		})
	end
	local function field(id, label, initial, placeholder, multiline)
		return ui.stack({
			ui.text(label),
			ui.input(id, { placeholder = placeholder, initial = initial or "", multiline = multiline }),
		})
	end
	local actions = { ui.button("Save customer", "save", {}, "primary"), cancel }
	if record then table.insert(actions, ui.button("Remove…", "confirm", {}, "ghost")) end
	return ui.card({
		ui.heading(if record then record.company else "New customer"),
		ui.row({
			field("company", "Company", record and record.company, "Company name"),
			field("contact", "Contact", record and record.contact, "Name or email"),
		}),
		ui.row({
			field("value", "Deal value (USD)", record and string.format("%.2f", record.value / 100), "0.00"),
			field("date", "Follow up on", record and record.date, "YYYY-MM-DD"),
		}),
		field("note", "Notes", record and record.note, "Next steps or requests", true),
		ui.row(actions),
	})
end

local function open(record, page)
	return ui.button(record.company, "edit", { id = record.id, page = page }, "ghost")
end

-- Keep each view small. Only the current slice travels to the client.
local function slice(data, key, records, size)
	local last = math.max(0, math.floor((#records - 1) / size) * size)
	local offset = math.clamp(data.offsets[key] or 0, 0, last)
	local rows = {}
	for i = offset + 1, math.min(#records, offset + size) do table.insert(rows, records[i]) end
	local controls = {}
	if offset > 0 then table.insert(controls, ui.button("Previous", "page", { key = key, offset = offset - size })) end
	if offset < last then table.insert(controls, ui.button("Next", "page", { key = key, offset = offset + size })) end
	return rows, if #controls > 0 then ui.row(controls) else nil
end

local function list(data, records, today, total)
	local actions = { ui.button("Add customer", "new", {}, "primary") }
	local toolbar = {
		ui.input("query", { initial = data.query, placeholder = "Company, contact or stage" }),
		ui.button("Find", "find"),
	}
	if data.query ~= "" then table.insert(toolbar, ui.button("Show all", "clear", {}, "ghost")) end
	local summary = tostring(#data.records) .. (if #data.records == 1 then " customer" else " customers")
	local items = {
		ui.row({ ui.heading(summary), ui.badge(money(total) .. " open"), ui.row(actions) }),
	}
	if #data.records == 0 then
		table.insert(items, ui.text("Add a customer to track a deal and set your first follow-up."))
		return ui.stack(items)
	end
	table.insert(items, ui.row(toolbar))
	local rows, pager = slice(data, "Customers", records, 8)
	local cells = {}
	for _, record in rows do
		table.insert(cells, {
			open(record, "Customers"),
			record.contact,
			ui.badge(record.stage),
			money(record.value),
			if contacts.due(record, today) then ui.badge(record.date, true) else record.date,
		})
	end
	table.insert(items, if #rows == 0 then ui.text("No matching customers.") else
		ui.table({ "Company", "Contact", "Stage", "Value", "Follow-up" }, cells))
	if pager then table.insert(items, pager) end
	if #records > 0 then
		table.insert(items, ui.csv(if data.query == "" then "Export CSV" else "Export matches", "customers"))
	end
	return ui.stack(items)
end

-- Export all matching records, including those beyond this page.
function app.export(data, action, _, ctx)
	assert(action == "customers")
	local records = contacts.query(data, ctx.today)
	local rows = array({})
	for _, customer in records do
		table.insert(rows, {
			customer.company, customer.contact, customer.stage, customer.value / 100, customer.date, customer.note,
		})
	end
	return {
		columns = { "Company", "Contact", "Stage", "Value (USD)", "Follow-up", "Notes" },
		rows = rows,
	}
end

local function board(data, pipeline, total)
	local columns = {}
	for index, stage in contacts.stages do
		local group = pipeline[stage]
		local rows, pager = slice(data, stage, group.entries, 3)
		local lane = {
			ui.heading(stage .. " · " .. #group.entries),
			ui.text(money(group.total)),
		}
		for _, record in rows do
			local card = { open(record, "Pipeline"), ui.text(money(record.value)) }
			local function move(label, to)
				return ui.button(label, "move", { id = record.id, stage = to }, "ghost")
			end
			local nextStage = contacts.stages[index + 1]
			if nextStage then table.insert(card, move("Move to " .. nextStage, nextStage)) end
			if index > 1 then table.insert(card, move("Back to " .. contacts.stages[index - 1], contacts.stages[index - 1])) end
			table.insert(lane, ui.card(card))
		end
		if pager then table.insert(lane, pager) end
		table.insert(columns, ui.stack(lane))
	end
	return ui.stack({ ui.heading(money(total) .. " in open deals"), ui.row(columns) })
end

local function followups(data, records, today)
	if #records == 0 then return ui.text("You’re caught up. No follow-ups due today.") end
	local items = { ui.heading("Due by " .. today .. " · " .. #records) }
	local rows, pager = slice(data, "Follow-ups", records, 6)
	for _, record in rows do
		local when = if record.date == today then "Today" else record.date
		table.insert(items, ui.card({
			ui.row({ open(record, "Follow-ups"), ui.text(record.contact), ui.badge(when, record.date < today) }),
			ui.text(record.note),
			ui.button("Mark done", "done", { id = record.id }),
		}))
	end
	if pager then table.insert(items, pager) end
	return ui.stack(items)
end

function app.view(data, ctx)
	local customers, pipeline, due, total = contacts.query(data, ctx.today)
	local function page(title, draw, ...)
		local active = data.editor and data.editor.page == title
		return { title = title, body = if active then editor(data) else draw(data, ...) }
	end
	return {
		title = "Customers",
		daily = true,
		pages = {
			page("Customers", list, customers, ctx.today, total),
			page("Pipeline", board, pipeline, total),
			page("Follow-ups", followups, due, ctx.today),
		},
	}
end

function app.update(data, action, args, fields)
	if action == "new" then
		data.editor = { page = "Customers" }
	elseif action == "edit" then
		data.editor = args
	elseif action == "cancel" then
		data.editor = nil
	elseif action == "save" then
		contacts.save(data, fields)
		data.editor = nil
	elseif action == "confirm" then
		data.editor.removing = true
	elseif action == "remove" then
		local _, index = contacts.find(data, data.editor.id)
		table.remove(data.records, index)
		data.editor = nil
	elseif action == "find" or action == "clear" then
		data.query = if action == "find" then fields.query else ""
		data.offsets.Customers = 0
	elseif action == "page" then
		data.offsets[args.key] = args.offset
	elseif action == "move" then
		contacts.find(data, args.id).stage = args.stage
	elseif action == "done" then
		contacts.find(data, args.id).date = ""
	else
		error("Unknown customer action")
	end
	return data
end

return app
