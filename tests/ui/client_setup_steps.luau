local t = require("heiko").test
local ui = require("ui")
local click, owner, quiet = ui.click, ui.assert_default_root, ui.quiet

t.screen("client_setup_steps recovers from a removed step and leaves clipboard under the provider", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-removed")
		owner(app, 'Setup(Plugin(SetupPage { plugin: "removed-provider", step: "removed-sign-in", at: Extension }))')
		app:assert_text("This setup step is unavailable.")
		quiet(app)
		click(app, "Continue")
		owner(app, "Issues { view: Board, column: None, filters: {} }")
		t.equal(ui.find_by_id(app, "composer-input"), nil)
		t.equal(#app:take_events(), 0)
		quiet(app)
		if app:root().platform == "desktop" then
			app:open("repos")
			app:assert_route("Setup(Repos)")
			owner(app)
			app:open("ready")
			app:assert_route("Setup(Cloning)")
			owner(app)
		end
		if app:root().platform == "desktop" then
			app:reset()
			app:resize(width, 900)
			app:open("client-setup-github")
			owner(app)
			quiet(app)
			click(app, "Copy code and open GitHub again")
			t.equal(app:take_clipboard(), { "WDJB-MJHT" })
			t.equal(app:take_desktop_actions(), {
				{ action = "open_url", target = "https://github.com/login/device" },
			})
			t.equal(app:take_events(), {})
			app:assert_layout_clean()
		end
	end
end)
