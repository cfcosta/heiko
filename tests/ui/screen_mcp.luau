-- Rendered MCP editor layout and validation. Use the same route as the Settings entry.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function add_heading(app)
	for _, el in ipairs(app:elements()) do
		if (el.kind == "heading" or el.kind == "text") and el.text == "Add server" then
			return el
		end
	end
	return nil
end

local function open_add_form(app)
	app:open("mcp")
	ui.click_button(app, "Add a server")
end

local function assert_editor_fits(app, left, top, width, height)
	app:assert_layout_clean()
	local heading = add_heading(app)
	t.equal(heading ~= nil, true, "the Add server form is drawn")
	t.equal(heading.x >= left and heading.x + heading.w <= left + width, true, "the heading fits horizontally")
	t.equal(heading.y >= top and heading.y + heading.h <= top + height, true, "the heading fits vertically")

	for _, label in ipairs({ "Cancel", "Save" }) do
		local btn = ui.find_button(app, label)
		t.equal(btn ~= nil, true, label .. " button is drawn")
		t.equal(btn.x >= left and btn.x + btn.w <= left + width, true, label .. " fits horizontally")
		t.equal(btn.y >= top and btn.y + btn.h <= top + height, true, label .. " fits vertically")
		app:assert_hittable(btn.id)
	end
end

t.screen("MCP Add server actions fit and can be clicked at each viewport", function(app)
	open_add_form(app)
	for _, viewport in ipairs({ { 1440, 900 }, { 720, 600 }, { 390, 844 }, { 615, 279 } }) do
		app:resize(viewport[1], viewport[2])
		assert_editor_fits(app, 0, 0, viewport[1], viewport[2])
	end
end)

t.screen("MCP Add server stays inside the phone preview", function(app)
	app:preview()
	open_add_form(app)
	assert_editor_fits(app, (1440 - 390) / 2, (900 - 844) / 2, 390, 844)
end)

t.screen("MCP Add server remains usable after validation and closes on Cancel", function(app)
	app:desktop()
	open_add_form(app)
	ui.click(app, "mcp-editor-entry")
	app:type('{"url":"https://example.invalid"}')
	ui.click_button(app, "Save")
	app:assert_text("use letters, digits")
	assert_editor_fits(app, 0, 0, 1440, 900)

	ui.click_button(app, "Cancel")
	t.equal(add_heading(app), nil, "Cancel closes the Add server form")
	t.equal(ui.find_button(app, "Add a server") ~= nil, true, "Cancel restores Add a server")
	app:assert_layout_clean()
end)
