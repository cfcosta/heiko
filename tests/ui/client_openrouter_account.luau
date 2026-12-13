local t = require("heiko").test
local ui = require("ui")
local click, owner, quiet = ui.click, ui.assert_default_root, ui.quiet

local TOKEN_CANARY = "sk-or-v1-secret-canary-ui-99182"
local AUTH_URL_CANARY = "https://openrouter.ai/auth?callback_url=http://127.0.0.1:8788/oauth2callback&code_challenge=secret-pkce-77312"
local CALLBACK_CANARY = "http://127.0.0.1:8788/oauth2callback?code=synthetic-ok-code"

local function publish_openrouter(app, data)
	local empty = json.decode("[]")
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = { { name = "heiko-openrouter", description = "OpenRouter", ui = true } },
			slots = empty,
			plugin_data = { ["heiko-openrouter"] = data },
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	})
end

local function openrouter_acts(app)
	local out = {}
	for _, event in ipairs(app:take_events()) do
		if type(event) == "table" and event.PluginAct and event.PluginAct.plugin == "heiko-openrouter" then
			table.insert(out, event.PluginAct.action)
		end
	end
	return out
end

local function assert_no_canary(app, canary)
	for _, element in app:elements() do
		assert(not element.text:find(canary, 1, true), "sensitive OpenRouter value leaked in UI element")
	end
end

t.screen("client_openrouter_account_replays_setup_and_models_lifecycle_and_same_label_switch", function(app)
	for _, width in { 390, 1440 } do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-welcome")
		if app:root().platform == "phone" then
			return
		end

		publish_openrouter(app, { sign_in = { state = "none" }, accounts = json.decode("[]") })
		click(app, "Get started")
		click(app, "OpenRouter")
		owner(app, 'Setup(Plugin { plugin: "heiko-openrouter", step: "sign-in" })')
		app:assert_text("Connect OpenRouter")
		app:take_events()

		-- Start -> Waiting -> Cancel -> Retry -> Callback
		click(app, "Sign in with OpenRouter")
		t.equal(openrouter_acts(app), { { ["do"] = "sign_in" } })

		publish_openrouter(app, {
			sign_in = { state = "waiting", url = AUTH_URL_CANARY },
			accounts = json.decode("[]"),
		})
		app:assert_text("Finish signing in in your browser")
		assert_no_canary(app, AUTH_URL_CANARY)
		click(app, "Cancel")
		t.equal(openrouter_acts(app), { { ["do"] = "cancel" } })

		publish_openrouter(app, { sign_in = { state = "none" }, accounts = json.decode("[]") })
		click(app, "Sign in with OpenRouter")
		t.equal(openrouter_acts(app), { { ["do"] = "sign_in" } })

		publish_openrouter(app, {
			sign_in = { state = "waiting", url = AUTH_URL_CANARY },
			accounts = json.decode("[]"),
		})
		click(app, "openrouter-paste")
		app:type(CALLBACK_CANARY)
		app:key("Enter")
		t.equal(openrouter_acts(app), { { ["do"] = "callback", url = CALLBACK_CANARY } })
		app:assert_layout_clean()

		-- Models placement: switch between two same-label accounts, then sign out.
		app:open("models")
		owner(app, "Models")
		publish_openrouter(app, {
			sign_in = { state = "connected", account = "Work" },
			accounts = {
				{ id = "acc-first", label = "Work", signed_in = true, active = true },
				{ id = "acc-second", label = "Work", signed_in = true, active = false },
			},
		})
		app:take_events()
		app:assert_text("Runs use OpenRouter (Work)")
		click(app, "Switch to Work")
		t.equal(openrouter_acts(app), { { ["do"] = "switch", account = "acc-second" } })

		click(app, "Sign out")
		t.equal(openrouter_acts(app), { { ["do"] = "sign_out" } })
		app:assert_layout_clean()
	end
end)

t.screen("client_openrouter_account_rejects_late_callback_redacts_tokens_and_blocks_actual_phone", function(app)
	for _, width in { 390, 1440 } do
		app:fresh()
		app:resize(width, 900)
		app:open("models")
		publish_openrouter(app, {
			sign_in = {
				state = "waiting",
				url = AUTH_URL_CANARY,
				token = TOKEN_CANARY,
			},
			api_key = TOKEN_CANARY,
			accounts = {
				{ id = "acc-secret", label = "Work", signed_in = true, active = true, api_key = TOKEN_CANARY },
			},
		})
		assert_no_canary(app, TOKEN_CANARY)
		assert_no_canary(app, AUTH_URL_CANARY)

		if app:root().platform == "phone" then
			for _, element in app:elements() do
				assert(not element.text:find("Sign in with OpenRouter", 1, true), "actual phone must not expose OpenRouter sign-in")
			end
		else
			app:open("client-setup-welcome")
			click(app, "Get started")
			click(app, "OpenRouter")
			owner(app, 'Setup(Plugin { plugin: "heiko-openrouter", step: "sign-in" })')
			app:take_events()

			-- Switch away to ChatGPT and back: paste buffer must not submit stale callback.
			click(app, "openrouter-paste")
			app:type(CALLBACK_CANARY)
			click(app, "ChatGPT")
			owner(app, 'Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })')
			click(app, "OpenRouter")
			owner(app, 'Setup(Plugin { plugin: "heiko-openrouter", step: "sign-in" })')
			click(app, "openrouter-paste")
			app:key("Enter")
			quiet(app)
			assert_no_canary(app, TOKEN_CANARY)
			assert_no_canary(app, AUTH_URL_CANARY)
			app:assert_layout_clean()
		end
	end
end)
