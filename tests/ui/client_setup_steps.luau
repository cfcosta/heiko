local t = require("heiko").test
local ui = require("ui")
local click, owner, quiet = ui.click, ui.assert_default_root, ui.quiet

-- The header names the active stage after the brand: "heiko Setup / <stage>".
local function assert_stage(app, stage)
	local elements = app:elements()
	for index, element in ipairs(elements) do
		if element.text == "/" then
			t.equal(elements[index + 1].text, stage)
			return
		end
	end
	error("the setup header shows no active stage")
end

local function provider(app, package, step)
	owner(app, string.format('Setup(Plugin { plugin: "%s", step: "%s" })', package, step))
end

t.screen("client_setup_steps shares Model progress while switching providers and keeps sign-in native", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-welcome")
		owner(app)
		app:assert_text("Coding agents on your repositories")
		app:take_events()
		click(app, "Get started")
		if app:root().platform == "phone" then
			app:assert_route("NewRun")
			t.equal(app:take_events(), {{ SetupFinished = { repos = {} } }})
			quiet(app)
		else
			provider(app, "heiko-chatgpt", "sign-in")
			assert_stage(app, "Model")
			quiet(app)
			for _ = 1, 2 do
				click(app, "OpenRouter")
				provider(app, "heiko-openrouter", "sign-in")
				assert_stage(app, "Model")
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
			-- Skipping offers the next provider while none is signed in; past
			-- the last one it reaches the next stage.
			click(app, "Skip for now")
			provider(app, "heiko-antigravity", "antigravity")
			click(app, "Skip for now")
			provider(app, "heiko-claude-code", "claude-code")
			click(app, "Skip for now")
			app:assert_route("Setup(Repos)")
			owner(app)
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
			owner(app)
			app:open("ready")
			app:assert_route("Setup(Ready)")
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
