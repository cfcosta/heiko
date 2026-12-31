local heiko = require("heiko")
local ui = heiko.ui
local trim = heiko.args.trim

-- One customer record shared by all three pages. Stable keys survive
-- reordering and removing another customer.
local customers = {}
customers.stages = { "Lead", "In talks", "Proposal", "Won" }

local function amount(text)
	local raw = trim(text)
	if raw == "" then return 0 end
	local dollars, cents = raw:match("^(%d+)%.(%d%d?)$")
	if not dollars then dollars, cents = raw:match("^(%d+)$"), "" end
	if not dollars or #dollars > 9 then
		error("Enter an amount like 1800 or 1800.50", 0)
	end
	return tonumber(dollars) * 100 + tonumber((cents .. "00"):sub(1, 2))
end

local function date(text)
	local raw = trim(text)
	if raw == "" then return "" end
	local seconds = rfc3339.parse(raw)
	if not seconds or rfc3339.format(seconds):sub(1, 10) ~= raw then
		error("Enter a real date in YYYY-MM-DD format", 0)
	end
	return raw
end

function customers.money(cents)
	local dollars = tostring(math.floor(cents / 100))
	local groups = dollars:reverse():gsub("(%d%d%d)", "%1,"):reverse():gsub("^,", "")
	local fraction = if cents % 100 == 0 then "" else string.format(".%02d", cents % 100)
	return "$" .. groups .. fraction
end

function customers.find(data, id)
	for index, record in data.records do
		if record.id == id then return record, index end
	end
	error("This customer has been removed", 0)
end

-- The same key on every page, for a card, a row or an editor.
function customers.key(record)
	return "customer-" .. tostring(record.id)
end

function customers.save(data, fields)
	local name = trim(fields.company)
	if name == "" or #name > 80 or name:find("%c") then
		error("Enter a short company name", 0)
	end
	local id = data.editor.id
	local contact = trim(fields.contact)
	if #contact > 100 or #fields.note > 1000 then
		error("Use up to 100 characters for the contact and 1000 for notes", 0)
	end
	-- Parse the whole edit before touching the record. Keep fields this
	-- version doesn't know about, including any added before a revert.
	local value = amount(fields.value)
	local followUp = date(fields.date)
	local note = trim(fields.note)
	local stage = if fields.stage and fields.stage ~= "" then trim(fields.stage) else nil
	if stage and not table.find(customers.stages, stage) then
		error("Choose a valid pipeline stage", 0)
	end
	local record = if id then customers.find(data, id) else { id = data.nextId, stage = customers.stages[1] }
	record.company = name
	record.contact = contact
	record.value = value
	record.date = followUp
	record.note = note
	if stage then record.stage = stage end
	if not id then
		data.nextId += 1
		table.insert(data.records, 1, record)
		data.query = ""
		data.stage = nil
		data.offsets.Customers = 0
	end
end

function customers.due(record, today)
	return record.date ~= "" and record.date <= today
end

function customers.query(data, today)
	local matches, due = {}, {}
	local needle = string.lower(data.query)
	local pipeline, open = {}, 0
	for _, stage in customers.stages do pipeline[stage] = { entries = {}, total = 0 } end
	for _, record in data.records do
		local text = string.lower(record.company .. " " .. record.contact .. " " .. record.stage)
		if (not data.stage or record.stage == data.stage) and string.find(text, needle, 1, true) then
			table.insert(matches, record)
		end
		if customers.due(record, today) then table.insert(due, record) end
		local group = pipeline[record.stage]
		table.insert(group.entries, record)
		group.total += record.value
		if record.stage ~= "Won" then open += record.value end
	end
	table.sort(due, function(a, b)
		if a.date == b.date then return a.id < b.id end
		return a.date < b.date
	end)
	return matches, pipeline, due, open
end

function customers.editor(data)
	local editing = data.editor
	local record = if editing.id then customers.find(data, editing.id) else nil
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
	if record then
		table.insert(actions, ui.button("Remove", "remove", {}, "ghost", {
			confirm = "Remove " .. record.company .. " and its follow-up?",
		}))
	end
	local body = { ui.heading(if record then record.company else "New customer") }
	if record then
		table.insert(body, ui.details({
			{ label = "Record", value = ui.mono("#" .. tostring(record.id)) },
			{ label = "Stage", value = ui.badge(record.stage) },
		}))
	end
	table.insert(body, ui.row({
		field("company", "Company", record and record.company, "Company name"),
		field("contact", "Contact", record and record.contact, "Name or email"),
	}))
	table.insert(body, ui.select("stage", customers.stages, {
		label = "Stage",
		initial = if record then record.stage else customers.stages[1],
	}))
	table.insert(body, ui.row({
		ui.stack({
			ui.text("Deal value (USD)"),
			ui.number("value", {
				prefix = "$",
				initial = if record then string.format("%.2f", record.value / 100) else "",
				placeholder = "0.00",
			}),
		}),
		ui.stack({
			ui.text("Follow up on"),
			ui.date("date", {
				initial = if record then record.date else "",
				placeholder = "YYYY-MM-DD",
			}),
		}),
	}))
	table.insert(body, field("note", "Notes", record and record.note, "Next steps or requests", true))
	table.insert(body, ui.row(actions))
	return ui.card(body)
end

function customers.open(record, page)
	return ui.button(record.company, "edit", { id = record.id, page = page }, "ghost")
end

-- Keep each view small. Only the current slice travels to the client.
function customers.slice(data, key, records, size)
	local last = math.max(0, math.floor((#records - 1) / size) * size)
	local offset = math.clamp(data.offsets[key] or 0, 0, last)
	local rows = {}
	for i = offset + 1, math.min(#records, offset + size) do table.insert(rows, records[i]) end
	local controls = {}
	if offset > 0 then table.insert(controls, ui.button("Previous", "page", { key = key, offset = offset - size })) end
	if offset < last then table.insert(controls, ui.button("Next", "page", { key = key, offset = offset + size })) end
	return rows, if #controls > 0 then ui.row(controls) else nil
end

function customers.list(data, records, today, total, pipeline, due)
	local actions = {}
	local filtered = data.stage ~= nil or data.query ~= ""
	if #records > 0 then
		table.insert(actions, ui.csv(if filtered then "Export matches" else "Export CSV", "customers"))
	end
	table.insert(actions, ui.button("Add customer", "new", {}, "primary"))
	local toolbar = {
		ui.input("query", { initial = data.query, placeholder = "Company, contact or stage" }),
		ui.button("Find", "find"),
	}
	if data.query ~= "" then table.insert(toolbar, ui.button("Clear", "clear", {}, "ghost")) end
	local summary = tostring(#data.records) .. (if #data.records == 1 then " customer" else " customers")
	local detail = if filtered then #records .. " matching" else customers.money(total) .. " open"
	local items = { ui.row({ ui.heading(summary), ui.badge(detail), ui.row(actions) }) }
	if #data.records == 0 then
		table.insert(items, ui.empty("Add a customer to track a deal and set your first follow-up."))
		return ui.stack(items)
	end
	local wonTotal = if pipeline and pipeline.Won then pipeline.Won.total else 0
	local dueCount = if due then #due else 0
	table.insert(items, ui.row({
		ui.metric("Customers", tostring(#data.records)),
		ui.metric("Open pipeline", customers.money(total), { tone = "info" }),
		ui.metric("Won", customers.money(wonTotal), { tone = "good" }),
		ui.metric("Due", tostring(dueCount), { tone = if dueCount > 0 then "warn" else "good" }),
	}))
	local combined = total + wonTotal
	if combined > 0 then
		local wonPct = math.floor((wonTotal * 100) / combined + 0.5)
		table.insert(items, ui.progress(wonPct, { label = "Closed won share", tone = "good" }))
	end
	table.insert(items, ui.row(toolbar))
	local function filter(stage)
		return ui.button(stage or "All", "stage", { stage = stage }, if stage == data.stage then "plain" else "ghost")
	end
	local stages = { filter(nil) }
	for _, stage in customers.stages do table.insert(stages, filter(stage)) end
	table.insert(items, ui.row(stages))
	local rows, pager = customers.slice(data, "Customers", records, 8)
	local cells, keys = {}, {}
	for _, record in rows do
		table.insert(keys, customers.key(record))
		local when = if record.date == "" then "—"
			elseif record.date == today then ui.badge("Today", true)
			elseif record.date < today then ui.badge("Overdue", true)
			else record.date
		table.insert(cells, {
			ui.stack({ customers.open(record, "Customers"), ui.text(record.contact) }),
			ui.badge(record.stage),
			customers.money(record.value),
			when,
		})
	end
	table.insert(items, if #rows == 0 then ui.empty("No matching customers.") else
		ui.table({ "Company", "Stage", "Value", "Follow-up" }, cells, { sortable = true, searchable = true, records = keys }))
	if pager then table.insert(items, pager) end
	return ui.stack(items)
end

-- Export all matching records, including those beyond this page.
function customers.export(data, action, _, ctx)
	assert(action == "customers")
	local records = customers.query(data, ctx.today)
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

return table.freeze(customers)
