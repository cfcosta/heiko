local t = require("heiko").test
local ui = require("ui")
local fixtures = require("fixtures")

t.screen("client_cli_setup continues only after enabling a working CLI", function(app)
	for _, provider in {
		{ label = "Antigravity", plugin = "heiko-antigravity", binary = "agy" },
		{ label = "Claude Code", plugin = "heiko-claude-code", binary = "claude" },
	} do
		app:fresh()
		app:open("client-setup-welcome")
		if app:root().platform == "phone" then return end
		ui.click(app, "Get started")
		ui.click(app, provider.label)
		fixtures.publish_plugin(app, provider.plugin, provider.label, { state = "checking" })
		app:assert_text("Checking")
		ui.assert_button_absent(app, "Continue")
		fixtures.publish_plugin(app, provider.plugin, provider.label, {
			state = "disabled",
		})
		app:take_events()
		ui.assert_button_absent(app, "Continue")
		ui.click(app, "Enable")
		t.equal(ui.plugin_actions(app, provider.plugin), { { ["do"] = "set_enabled", enabled = true } })

		local missing = "`" .. provider.binary .. "` was not found on PATH"
		fixtures.publish_plugin(app, provider.plugin, provider.label, {
			state = "unavailable", error = missing,
		})
		app:assert_text(missing)
		ui.assert_button_absent(app, "Continue")
		ui.click(app, "Refresh")
		t.equal(ui.plugin_actions(app, provider.plugin), { { ["do"] = "refresh" } })

		fixtures.publish_plugin(app, provider.plugin, provider.label, {
			state = "ready", model_count = 3, binary_path = "/opt/" .. provider.binary,
		})
		app:assert_text("3 models available")
		ui.click(app, "Continue")
		app:assert_route("NewRun")
		ui.quiet(app)
	end
end)
