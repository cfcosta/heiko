local t = require("heiko").test
local ui = require("ui")

for _, platform in ipairs({ "desktop", "phone" }) do
	t.screen("MCP settings distinguish shared and checkout servers on " .. platform, function(app)
		app[platform](app)
		app:open("mcp")
		ui.assert_default_root(app)
		t.equal(string.find(app:route(), "project", 1, true), nil)
		app:take_events()
		app:assert_text("user file · connected")
		app:assert_text("settings · Runs in a checkout")
		ui.assert_button_absent(app, "Edit linear")
		ui.assert_button_hittable(app, "Edit git")
		t.equal(#ui.find_buttons(app, "Reconnect"), 1)
		t.equal(#ui.find_buttons(app, "Remove"), 2)
		ui.click_button(app, "Reconnect")
		t.equal(ui.plugin_actions(app, "heiko-mcp"), { {act = "reconnect", server = "linear"} })
		ui.click_button(app, "Disable")
		t.equal(ui.plugin_actions(app, "heiko-mcp"), { {act = "enable", name = "linear", enabled = false} })
		app:assert_layout_clean()
	end)
end
