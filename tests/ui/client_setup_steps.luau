local t = require("heiko").test

local function owner(app)
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
	t.equal(root.body_adapter, false)
end

local function provider(app, package, step)
	app:assert_route(string.format('Setup(Plugin { plugin: "%s", step: "%s" })', package, step))
	owner(app)
end

local function click(app, label)
	app:assert_hittable(label)
	app:click(label)
end

local function quiet(app)
	t.equal(app:take_events(), {})
	t.equal(app:take_clipboard(), {})
	t.equal(app:take_desktop_actions(), {})
end

t.screen("client_setup_steps shares Model progress while switching providers and keeps sign-in native", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-welcome")
		owner(app)
		app:assert_text("Set up heiko")
		app:take_events()
		click(app, "Get started")
		if app:root().platform == "phone" then
			app:assert_route("NewRun")
			t.equal(app:take_events(), {{ SetupFinished = { repos = {} } }})
			quiet(app)
		else
			provider(app, "heiko-chatgpt", "sign-in")
			app:assert_text("Current stage: Model")
			quiet(app)
			for _ = 1, 2 do
				click(app, "OpenRouter")
				provider(app, "heiko-openrouter", "sign-in")
				app:assert_text("Current stage: Model")
				app:assert_layout_clean()
				quiet(app)
				click(app, "ChatGPT")
				provider(app, "heiko-chatgpt", "sign-in")
				quiet(app)
			end

			app:open("client-setup-plan-signing-in")
			app:take_events()
			local callback = "plugin-input-heiko-chatgpt-chatgpt-callback.draft"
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
			assert(events[1].PluginAct.setup_scope:find("heiko-setup-child/", 1, true) == 1)
			click(app, "OpenRouter")
			provider(app, "heiko-openrouter", "sign-in")
			click(app, "Skip for now")
			app:assert_route("Setup(Repos)")
			t.equal(app:root().kind, "native")
			for _, event in app:take_events() do t.equal(event, "RefreshRepos") end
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
		assert(not app:route():find("removed-provider", 1, true))
		for _, event in app:take_events() do assert(event.SetupFinished) end
		quiet(app)
		if app:root().platform == "desktop" then
			app:open("repos")
			app:assert_route("Setup(Repos)")
			t.equal(app:root().kind, "native")
			app:open("ready")
			app:assert_route("Setup(Ready)")
			t.equal(app:root().kind, "native")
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
