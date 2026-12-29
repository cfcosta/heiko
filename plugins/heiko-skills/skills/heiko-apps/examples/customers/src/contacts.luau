-- One customer record shared by all three pages. Stable keys survive
-- reordering and removing another customer.
local contacts = {}
contacts.stages = { "Lead", "In talks", "Proposal", "Won" }

local function trim(text)
	return string.match(text, "^%s*(.-)%s*$")
end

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

function contacts.money(cents)
	local dollars = tostring(math.floor(cents / 100))
	local groups = dollars:reverse():gsub("(%d%d%d)", "%1,"):reverse():gsub("^,", "")
	local fraction = if cents % 100 == 0 then "" else string.format(".%02d", cents % 100)
	return "$" .. groups .. fraction
end

function contacts.find(data, id)
	for index, record in data.records do
		if record.id == id then return record, index end
	end
	error("This customer has been removed", 0)
end

function contacts.save(data, fields)
	local name = trim(fields.company)
	if name == "" or #name > 80 or name:find("%c") then
		error("Enter a short company name", 0)
	end
	local id = data.editor.id
	local contact = trim(fields.contact)
	if #contact > 100 or #fields.note > 1000 then
		error("Use up to 100 characters for the contact and 1000 for notes", 0)
	end
	local record = {
		id = id or data.nextId,
		company = name,
		contact = contact,
		value = amount(fields.value),
		date = date(fields.date),
		note = trim(fields.note),
		stage = contacts.stages[1],
	}
	if id then
		local previous, index = contacts.find(data, id)
		record.stage = previous.stage
		data.records[index] = record
	else
		data.nextId += 1
		table.insert(data.records, 1, record)
		data.query = ""
		data.offsets.Customers = 0
	end
end

function contacts.due(record, today)
	return record.date ~= "" and record.date <= today
end

function contacts.query(data, today)
	local customers, due = {}, {}
	local pipeline, open = {}, 0
	for _, stage in contacts.stages do pipeline[stage] = { entries = {}, total = 0 } end
	for _, record in data.records do
		local text = string.lower(record.company .. " " .. record.contact .. " " .. record.stage)
		if string.find(text, string.lower(data.query), 1, true) then table.insert(customers, record) end
		if contacts.due(record, today) then table.insert(due, record) end
		local group = pipeline[record.stage]
		table.insert(group.entries, record)
		group.total += record.value
		if record.stage ~= "Won" then open += record.value end
	end
	table.sort(due, function(a, b)
		if a.date == b.date then return a.id < b.id end
		return a.date < b.date
	end)
	return customers, pipeline, due, open
end

return table.freeze(contacts)
