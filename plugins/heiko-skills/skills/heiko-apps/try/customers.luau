-- A Codemode session. The caller supplies the app's files as 'source'.
local draft = tools.workspace_read({ app = source.app })
assert(not draft.change.base and not next(draft.change.files), "Resume the existing tracker instead")
draft.change.files = source.files
local saved = tools.workspace_save(draft)
assert(#tools.app_test(saved.change).tests > 0, "The example must include its tests")
local app = tools.app_publish(saved.change)
assert(#app.view.pages == 3)

local function press(page, label, fields)
	local index = 0
	local function find(node)
		if node.piece == "button" then
			index += 1
			if node.label == label then return index end
		elseif node.piece == "table" then
			for _, row in node.rows do
				for _, cell in row do
					local match = find(cell)
					if match then return match end
				end
			end
		elseif node.children then
			for _, child in node.children do
				local match = find(child)
				if match then return match end
			end
		end
		return nil
	end
	local index = assert(find(app.view.pages[page].body), "Missing button " .. label)
	app = tools.app_press({ target = app.target, page = page, button = index, fields = fields })
end

press(1, "Add customer")
press(1, "Save customer", {
	company = "Orbit",
	contact = "Lea Chen",
	value = "18400",
	date = "2026-10-12",
	note = "Needs a CSV export before signing.",
})
press(2, "Move to In talks")
press(2, "Move to Proposal")
press(1, "Orbit")
press(1, "Save customer", { contact = "Lea" })
press(3, "Mark done")
local all = tools.app_read({ app = app.target.app }).data.records
assert(#all == 1 and all[1].company == "Orbit" and all[1].contact == "Lea")
assert(all[1].value == 1840000 and all[1].date == "" and all[1].stage == "Proposal")
return app.target
