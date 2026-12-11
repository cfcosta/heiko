-- Rendered MCP editor layout and validation. Persistence is tested in heiko-ui/tests/mcp.rs.
local heiko = require("heiko")
local t = heiko.test

local function add_dialog(app)
	for _, el in ipairs(app:elements()) do
		if el.kind == "dialog" and el.text == "Add server" then
			return el
		end
	end
	return nil
end

local function assert_dialog_fits(app, left, top, width, height)
	app:assert_layout_clean()
	local dialog = add_dialog(app)
	t.equal(dialog ~= nil, true, "the Add server dialog is drawn")
	t.equal(dialog.x >= left and dialog.x + dialog.w <= left + width, true, "the dialog fits horizontally")
	t.equal(dialog.y >= top and dialog.y + dialog.h <= top + height, true, "the dialog fits vertically")

	for _, label in ipairs({ "Cancel", "Save" }) do
		app:assert_inside(label, "Add server")
		app:assert_hittable(label)
	end
end

t.screen("MCP Add server actions fit and can be clicked at each viewport", function(app)
	app:open("mcp-add")
	for _, viewport in ipairs({ { 1440, 900 }, { 720, 600 }, { 390, 844 }, { 615, 279 } }) do
		app:resize(viewport[1], viewport[2])
		assert_dialog_fits(app, 0, 0, viewport[1], viewport[2])
	end
end)

t.screen("MCP Add server stays inside the phone preview", function(app)
	app:preview()
	app:open("mcp-add")
	assert_dialog_fits(app, (1440 - 390) / 2, (900 - 844) / 2, 390, 844)
end)

t.screen("MCP Add server remains usable after validation and closes on Cancel", function(app)
	app:desktop()
	app:open("mcp-add")
	app:click("Save")
	app:assert_text("The entry is not JSON")
	assert_dialog_fits(app, 0, 0, 1440, 900)

	app:click("Cancel")
	t.equal(add_dialog(app), nil, "Cancel closes the Add server dialog")
	app:assert_layout_clean()
end)
