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

local function has(app, label)
	for _, el in app:elements() do
		if el.text == label then return el end
	end
	return nil
end

local function assert_summary(app)
	local root = app:root()
	assert(root.kind == "luau" and root.owner.package == "heiko-default-root")
	assert(root.owner.contribution == "window" and not root.body_adapter)
	local rendered = json.encode(app:elements())
	assert(not rendered:find("mcp-config-secret-canary-9031", 1, true))
	assert(not rendered:find("https://example.invalid/", 1, true))
end

t.screen("client_mcp_summary scopes equal names and preserves inherited rows after reorder", function(app)
	for _, width in {390, 1440} do
		app:resize(width, if width == 390 then 844 else 900)
		app:open("client-mcp-global")
		assert_summary(app)
		app:assert_visible("Global servers")
		app:assert_visible("shared-name")
		app:assert_visible("Connected")
		assert(not has(app, "Inherited"))
		assert(#app:take_events() == 0)

		app:open("client-mcp-project")
		assert_summary(app)
		assert(app:route():find('"project": "mcp-work"', 1, true))
		app:assert_visible("Project servers")
		app:assert_visible("shared-name")
		app:assert_visible("Connecting")
		app:assert_visible("Inherited")
		local before = assert(has(app, "shared-name")).id
		app:open("client-mcp-reordered")
		assert_summary(app)
		assert(assert(has(app, "shared-name")).id == before, "MCP row identity changed on reorder")
		app:assert_visible("Failed")
		app:assert_visible("Inherited")
		assert(#app:take_events() == 0)
	end
end)

t.screen("client_mcp_summary maintains project scope through disconnect and a late global refresh", function(app)
	app:open("client-mcp-other-project")
	assert_summary(app)
	local expected = assert(has(app, "shared-name")).id
	assert(app:route():find('"project": "mcp-other"', 1, true))
	app:assert_visible("Disconnected")
	assert(not has(app, "Inherited"))

	app:open("client-mcp-offline")
	app:assert_visible("Offline · showing last known status")
	app:assert_visible("Disconnected")
	app:open("client-mcp-late-global")
	app:assert_visible("Disconnected")
	assert(not has(app, "Failed"))
	assert(assert(has(app, "shared-name")).id == expected)

	app:open("client-mcp-reconnected")
	assert_summary(app)
	assert(not has(app, "Offline · showing last known status"))
	app:assert_visible("Disconnected")
	assert(#app:take_events() == 0)
end)

t.screen("client_mcp_summary distinguishes loading, empty and denied and keeps preview redacted", function(app)
	app:open("client-mcp-loading")
	assert_summary(app)
	app:assert_visible("Loading MCP servers…")
	assert(not has(app, "No MCP servers configured"))

	app:open("client-mcp-empty")
	assert_summary(app)
	app:assert_visible("No MCP servers configured")
	assert(not has(app, "Loading MCP servers…"))

	app:open("client-mcp-denied")
	assert_summary(app)
	app:assert_visible("Access to these MCP servers was denied.")
	assert(not has(app, "shared-name") and not has(app, "No MCP servers configured"))

	app:preview()
	app:open("client-mcp-project")
	assert_summary(app)
	app:assert_visible("shared-name")
	assert(not has(app, "Manage MCP servers"))
	assert(#app:take_events() == 0)
end)

t.screen("client_mcp_summary keeps the existing desktop management route explicit", function(app)
	app:open("client-mcp-global")
	assert_summary(app)
	if app:root().platform == "phone" then
		assert(not has(app, "Manage MCP servers"))
		return
	end
	app:assert_hittable("Manage MCP servers")
	app:click("Manage MCP servers")
	assert(app:route():find('"manage": "true"', 1, true))
	assert(app:root().body_adapter)
	assert(#app:take_events() == 0)
	app:preview()
	assert_summary(app)
	app:assert_visible("shared-name")
	assert(not has(app, "Manage MCP servers"))
end)
