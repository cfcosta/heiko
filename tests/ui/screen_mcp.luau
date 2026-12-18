-- Rendered MCP editor layout and validation. Persistence is tested in heiko-ui/tests/mcp.rs.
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
	app:open("mcp-add")
	if add_heading(app) == nil then
		ui.click_button(app, "Add a server")
	end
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
	ui.click_button(app, "Save")
	app:assert_text("Server name must use letters, digits, '-' or '_'.")
	assert_editor_fits(app, 0, 0, 1440, 900)

	ui.click_button(app, "Cancel")
	t.equal(add_heading(app), nil, "Cancel closes the Add server form")
	t.equal(ui.find_button(app, "Add a server") ~= nil, true, "Cancel restores Add a server")
	app:assert_layout_clean()
end)

local function has(app, label)
	for _, el in app:elements() do
		if el.text == label then return el end
	end
	return nil
end

-- The page title is a breadcrumb: the scope, then "MCP servers", on one line.
local function assert_scope(app, scope)
	local title = nil
	for _, el in app:elements() do
		if el.kind == "heading" and el.text == "MCP servers" then
			title = el
		end
	end
	assert(title ~= nil, "missing the MCP servers title")
	for _, el in app:elements() do
		if
			el.text == scope
			and el.x + el.w <= title.x
			and el.y >= title.y
			and el.y + el.h <= title.y + title.h
		then
			app:assert_visible(el.id)
			return
		end
	end
	error("the title does not name the scope " .. scope)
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
		assert_scope(app, "Global")
		app:assert_visible("shared-name")
		app:assert_visible("Connected")
		assert(not has(app, "Inherited"))
		assert(#app:take_events() == 0)

		app:open("client-mcp-project")
		assert_summary(app)
		assert(app:route():find('"project": "mcp-work"', 1, true))
		assert_scope(app, "Project")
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
	assert(not app:root().body_adapter)
	assert(#app:take_events() == 0)
	app:preview()
	assert_summary(app)
	app:assert_visible("shared-name")
	assert(not has(app, "Manage MCP servers"))
end)
