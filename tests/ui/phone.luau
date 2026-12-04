-- What a phone draws, held where the layout laws alone let it slip: each
-- check is one of the phone's leftovers of ADR 0075's last pass.
local heiko = require("heiko")
local t = heiko.test

-- The probed elements of `kind` whose text starts with `prefix`.
local function probed(app, kind, prefix)
	local found = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == kind and string.sub(el.text, 1, #prefix) == prefix then
			table.insert(found, el)
		end
	end
	return found
end

t.screen("a setting's choices stay on one line on a phone", function(app)
	app:phone()
	app:open("agent-new")
	app:assert_layout_clean()
	local models = probed(app, "segment", "gpt-")
	t.equal(#models >= 4, true, "every model is a choice")
	for _, model in ipairs(models) do
		t.equal(model.y, models[1].y, model.text .. " is on the first model's line")
	end
end)

t.screen("an agent's events stay inside a phone", function(app)
	app:phone()
	app:open("agent")
	app:assert_layout_clean()
	local data = probed(app, "mono", '{"number":412')
	t.equal(#data, 1, "the first event's data is drawn")
	t.equal(data[1].x + data[1].w <= 391, true, "it wraps inside the phone")
end)

t.screen("a plugin's modal is over the phone it is drawn on", function(app)
	app:preview()
	app:open("mcp-add")
	app:assert_layout_clean()
	for _, word in ipairs({ "Cancel", "Save" }) do
		local found = probed(app, "button", word)
		t.equal(#found, 1, word .. " is drawn")
		-- The phone is 390 wide, in the middle of the window.
		local left = (1440 - 390) / 2
		t.equal(found[1].x >= left and found[1].x + found[1].w <= left + 390, true, word .. " is on the phone")
	end
end)

t.screen("a test's name stays beside its mark on a phone", function(app)
	app:phone()
	app:open("plugins-yours-entry")
	app:assert_layout_clean()
	local names = probed(app, "mono", "push · ")
	t.equal(#names, 5, "every test is listed")
	for _, name in ipairs(names) do
		t.equal(name.x, names[1].x, name.text .. " starts where the others do")
	end
end)
