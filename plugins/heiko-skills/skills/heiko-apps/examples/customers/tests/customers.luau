local t = require("heiko").test
local app = require("app")
local customers = require("customers")

local today = { today = "2026-10-12" }
local fields = { company = "Orbit", contact = "Lea", note = "Send the proposal", date = today.today, value = "18400.50" }

local function add(data, values)
	app.update(data, "new", {}, {})
	return app.update(data, "save", {}, values)
end

local function pages(data)
	local by_title = {}
	for _, page in app.view(data, today).pages do
		by_title[page.title] = page
	end
	return by_title
end

t.case("one deal moves across three views without copying a customer", function()
	local data = add(app.init(), fields)
	local rows, stages, due, open = customers.query(data, today.today)
	t.equal(#rows, 1)
	t.equal(stages.Lead.total, 1840050)
	t.equal(customers.money(open), "$18,400.50")
	t.equal(due[1].company, "Orbit")
	app.update(data, "move", { id = 1, stage = "Won" }, {})
	app.update(data, "done", { id = 1 }, {})
	local all, board, later, remaining = customers.query(data, today.today)
	t.equal(all[1].stage, "Won")
	t.equal(#board.Won.entries, 1)
	t.equal(remaining, 0)
	t.equal(#later, 0)
end)

t.case("editor drafts follow the customer even when form values match", function()
	local data = add(add(app.init(), fields), fields)
	for id = 1, 2 do
		app.update(data, "edit", { id = id, page = "Customers" }, {})
		t.equal(pages(data).Customers.record, "customer-" .. tostring(id))
		app.update(data, "cancel", {}, {})
	end
	app.update(data, "new", {}, {})
	t.equal(pages(data).Customers.record, nil)
end)

t.case("editing after a revert keeps fields added by a newer version", function()
	local data = add(app.init(), fields)
	data.records[1].email = "lea@example.com"
	app.update(data, "edit", { id = 1, page = "Customers" }, {})
	local edited = table.clone(fields)
	edited.note = "Call on Friday"
	app.update(data, "save", {}, edited)
	t.equal(data.records[1].note, edited.note)
	t.equal(data.records[1].email, "lea@example.com")
end)

t.case("dates are inclusive and invalid edits never replace the old record", function()
	local data = add(app.init(), fields)
	local _, _, earlier = customers.query(data, "2026-10-11")
	t.equal(#earlier, 0)
	app.update(data, "edit", { id = 1, page = "Customers" }, {})
	for key, value in { date = "2026-02-29", value = "-100", company = "   " } do
		local invalid = table.clone(fields)
		invalid[key] = value
		t.equal(pcall(app.update, data, "save", {}, invalid), false)
	end
	t.equal(data.records[1].date, today.today)
	t.equal(data.records[1].value, 1840050)
end)

t.case("search and removal address stable ids across pages", function()
	local data = app.init()
	for i = 1, 20 do
		local values = table.clone(fields)
		values.company = "Customer " .. i
		add(data, values)
	end
	app.update(data, "find", {}, { query = "customer 12" })
	local rows = customers.query(data, today.today)
	t.equal(#rows, 1)
	app.update(data, "edit", { page = "Customers", id = rows[1].id }, {})
	app.update(data, "confirm", {}, {})
	app.update(data, "remove", {}, {})
	t.equal(#data.records, 19)
	t.equal(customers.find(data, 13).company, "Customer 13")
	local visible = pages(data)
	for _, title in { "Customers", "Pipeline", "Follow-ups" } do
		assert(visible[title], "Missing page " .. title)
	end
end)

t.case("export includes every matching page and keeps numeric amounts", function()
	local data = add(app.init(), fields)
	for i = 1, 10 do
		local copy = table.clone(fields)
		copy.company = "Café " .. i
		add(data, copy)
	end
	t.equal(#app.export(data, "customers", {}, today).rows, 11)
	app.update(data, "find", {}, { query = "Café" })
	app.update(data, "page", { key = "Customers", offset = 8 })
	local sheet = app.export(data, "customers", {}, today)
	t.equal(#sheet.rows, 10)
	t.equal(sheet.rows[1], { "Café 10", "Lea", "Lead", 18400.5, today.today, "Send the proposal" })
	t.equal(sheet.rows[10][1], "Café 1")
end)

t.case("stage filters combine with search and export without narrowing the pipeline", function()
	local data = add(app.init(), fields)
	app.update(data, "move", { id = 1, stage = "Proposal" }, {})
	add(data, fields)
	app.update(data, "page", { key = "Customers", offset = 8 })
	app.update(data, "stage", { stage = "Lead" }, { query = "Lea" })
	local rows, board, due = customers.query(data, today.today)
	t.equal(data.offsets.Customers, 0)
	t.equal(#rows, 1)
	t.equal(rows[1].id, 2)
	t.equal(#board.Proposal.entries, 1)
	t.equal(#due, 2)
	t.equal(#app.export(data, "customers", {}, today).rows, 1)
	app.update(data, "find", {}, { query = "absent" })
	t.equal(#app.export(data, "customers", {}, today).rows, 0)
	app.update(data, "clear", {}, {})
	t.equal(#app.export(data, "customers", {}, today).rows, 1)
	app.update(data, "stage", {}, { query = "" })
	t.equal(#app.export(data, "customers", {}, today).rows, 2)
end)

t.case("editor stage select validates and updates the deal stage", function()
	local data = add(app.init(), fields)
	app.update(data, "edit", { id = 1, page = "Customers" }, {})
	local edited = table.clone(fields)
	edited.stage = "Proposal"
	app.update(data, "save", {}, edited)
	t.equal(data.records[1].stage, "Proposal")
	app.update(data, "edit", { id = 1, page = "Customers" }, {})
	edited.stage = "Unknown"
	t.equal(pcall(app.update, data, "save", {}, edited), false)
	t.equal(data.records[1].stage, "Proposal")
end)

t.case("views showcase metrics, board, chart, timeline, alert and typed inputs", function()
	local function has_piece(node, kind)
		if type(node) ~= "table" then return false end
		if node.piece == kind then return true end
		for _, child in node.children or {} do
			if has_piece(child, kind) then return true end
		end
		for _, col in node.columns or {} do
			for _, item in col.items or {} do
				if has_piece(item, kind) then return true end
			end
		end
		for _, item in node.items or {} do
			for _, child in item.children or {} do
				if has_piece(child, kind) then return true end
			end
		end
		return false
	end

	local empty = pages(app.init())
	t.equal(has_piece(empty.Customers.body, "empty"), true)
	t.equal(has_piece(empty["Follow-ups"].body, "empty"), true)

	local overdue = table.clone(fields)
	overdue.date = "2026-10-10"
	local data = add(app.init(), overdue)
	local view = pages(data)
	t.equal(has_piece(view.Customers.body, "metric"), true)
	t.equal(has_piece(view.Customers.body, "progress"), true)
	t.equal(has_piece(view.Customers.body, "table"), true)
	t.equal(has_piece(view.Pipeline.body, "board"), true)
	t.equal(has_piece(view.Pipeline.body, "chart"), true)
	t.equal(has_piece(view["Follow-ups"].body, "alert"), true)
	t.equal(has_piece(view["Follow-ups"].body, "timeline"), true)

	app.update(data, "edit", { id = 1, page = "Customers" }, {})
	local editor = pages(data).Customers.body
	t.equal(has_piece(editor, "details"), true)
	t.equal(has_piece(editor, "choice"), true)
	t.equal(has_piece(editor, "input"), true)
end)
