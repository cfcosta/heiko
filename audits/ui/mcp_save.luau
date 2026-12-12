local t = require("heiko").test
local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end
local function read(app, id)
	for _, el in ipairs(app:elements()) do
		if el.id == id then return el.text end
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#158 MCP retains rejected Add on " .. mode, function(app)
		app[mode](app)
		app:open("mcp")
		click(app, "Add a server")
		local name = "plugin-input-heiko-mcp-mcp-name.draft"
		local entry = "plugin-input-heiko-mcp-mcp-entry.draft"
		local json = '{"url":"https://example.invalid/mcp"}'
		click(app, name)
		app:type("temp")
		click(app, entry)
		app:type(json)
		app:take_events()
		click(app, "Save")
		local sent = 0
		for _, e in ipairs(app:take_events()) do
			if e.PluginAct then
				t.equal(e.PluginAct.plugin, "heiko-mcp")
				t.equal(e.PluginAct.action.name, "temp")
				t.equal(e.PluginAct.action.entry.url, "https://example.invalid/mcp")
				sent += 1
			end
		end
		t.equal(sent, 1)
		app:host_update({ Alert = { title = "heiko-mcp could not do that", message = "Could not save settings" } })
		if not read(app, name) then click(app, "Add a server") end
		t.equal(read(app, entry), json)
		t.equal(read(app, name), "temp")
	end)
end
