local t = require("heiko").test
local ui = require("ui")
local click, owner, quiet = ui.click, ui.assert_default_root, ui.quiet

local function provider(app, package, step)
	owner(app, string.format('Setup(Plugin(SetupPage { plugin: "%s", step: "%s", at: Model }))', package, step))
end

t.screen("client_setup_steps switches providers without opening the repository picker and keeps sign-in native", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-welcome")
		owner(app)
		app:assert_text("Meet your team")
		app:take_events()
		click(app, "Get started")
		if app:root().platform == "phone" then
			app:assert_route("Issues { view: Board, column: None, filters: {} }")
			t.equal(#app:take_events(), 0)
			quiet(app)
		else
			provider(app, "heiko-chatgpt", "sign-in")
			quiet(app)
			for _ = 1, 2 do
				click(app, "OpenRouter")
				provider(app, "heiko-openrouter", "sign-in")
				app:assert_layout_clean()
				quiet(app)
				click(app, "ChatGPT")
				provider(app, "heiko-chatgpt", "sign-in")
				quiet(app)
			end

			app:open("client-setup-plan-signing-in")
			app:take_events()
			local callback = "chatgpt-callback"
			click(app, callback)
			app:type("http://localhost:1455/auth/callback?code=unsent-fake-code")
			click(app, "OpenRouter")
			provider(app, "heiko-openrouter", "sign-in")
			click(app, "ChatGPT")
			provider(app, "heiko-chatgpt", "sign-in")
			click(app, callback)
			app:key("Enter")
			quiet(app)
			click(app, "Cancel")
			local events = app:take_events()
			t.equal(#events, 1)
			t.equal(events[1].PluginAct.plugin, "heiko-chatgpt")
			t.equal(events[1].PluginAct.action, { ["do"] = "cancel" })
			click(app, "OpenRouter")
			provider(app, "heiko-openrouter", "sign-in")
			click(app, "Skip for now")
			owner(app, "Issues { view: Board, column: None, filters: {} }")
			for _, event in app:take_events() do assert(event ~= "RefreshRepos") end
			quiet(app)
		end
	end
end)

t.screen("client_setup_steps recovers from a removed step and leaves clipboard under the provider", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-removed")
		provider(app, "removed-provider", "removed-sign-in")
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
