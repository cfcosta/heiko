-- A Codemode session. The caller supplies the app's files as 'source'.
local draft = tools.workspace_read({ app = source.app })
assert(not next(draft.files), "Resume the existing console instead")
draft.files = source.files
local saved = tools.workspace_save(draft)
assert(#tools.app_test(saved.revision).tests > 0, "The example must include its tests")
local app = tools.app_publish(saved.revision)
assert(#app.view.pages == 2)

local function press(page, label, fields)
	local index = 0
	local function find(node)
		if node.piece == "button" or node.piece == "switch" then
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
	local button = assert(find(app.view.pages[page].body), "Missing button " .. label)
	app = tools.app_press({ target = app.target, page = page, button = button, fields = fields })
end

-- Hiring is for the person. A press by an agent is refused, and nothing changes.
local hired, why = pcall(press, 1, "Hire agent", {
	new_name = "scout",
	new_purpose = "Watch releases and summarize updates",
})
assert(not hired and string.find(tostring(why), "Only the person can press", 1, true))
for _, peer in ipairs(tools.agent_peers({})) do
	assert(peer.name ~= "scout")
end

return app.target
