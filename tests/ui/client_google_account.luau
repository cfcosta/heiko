local t = require("heiko").test
local ui = require("ui")
local click, owner, quiet = ui.click, ui.assert_default_root, ui.quiet

local ACCESS_TOKEN_CANARY = "ya29.a0secret-google-canary-ui-88123"
local CLIENT_SECRET_CANARY = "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1"
local AUTH_URL_CANARY = "https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http://127.0.0.1:8787/oauth2callback&code_challenge=secret-google-pkce-77312"
local CALLBACK_CANARY = "http://127.0.0.1:8787/oauth2callback?code=synthetic-google-ok-code"

local function publish_google(app, data)
	local empty = json.decode("[]")
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = { { name = "heiko-google", description = "Google AI Ultra", ui = true } },
			slots = empty,
			plugin_data = { ["heiko-google"] = data },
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

local function google_acts(app)
	local out = {}
	for _, event in ipairs(app:take_events()) do
		if type(event) == "table" and event.PluginAct and event.PluginAct.plugin == "heiko-google" then
			table.insert(out, event.PluginAct.action)
		end
	end
	return out
end

local function assert_no_canary(app, canary)
	for _, element in app:elements() do
		assert(not element.text:find(canary, 1, true), "sensitive Google value leaked in UI element")
	end
end

t.screen("client_google_account_signin_consent_cancel_and_switch_with_fake_provider", function(app)
	for _, width in { 390, 1440 } do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-welcome")
		if app:root().platform == "phone" then
			return
		end

		publish_google(app, {
			configured = true,
			sign_in = { state = "none" },
			accounts = json.decode("[]"),
		})
		click(app, "Get started")
		click(app, "Google")
		owner(app, 'Setup(Plugin { plugin: "heiko-google", step: "sign-in" })')
		app:assert_text("Connect Google AI Ultra")
		app:take_events()

		-- Normal sign-in preserves force_consent = false.
		click(app, "Sign in with Google")
		t.equal(google_acts(app), { { ["do"] = "sign_in", force_consent = false } })

		-- Waiting -> Cancel.
		publish_google(app, {
			configured = true,
			sign_in = { state = "waiting", url = AUTH_URL_CANARY },
			accounts = json.decode("[]"),
		})
		app:assert_text("Finish signing in in your browser")
		assert_no_canary(app, AUTH_URL_CANARY)
		click(app, "Cancel")
		t.equal(google_acts(app), { { ["do"] = "cancel" } })

		-- Failed -> Retry preserves force_consent = true across provider tab round-trip.
		publish_google(app, {
			configured = true,
			sign_in = { state = "failed", error = "Consent required" },
			accounts = json.decode("[]"),
		})
		click(app, "ChatGPT")
		owner(app, 'Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })')
		click(app, "Google")
		owner(app, 'Setup(Plugin { plugin: "heiko-google", step: "sign-in" })')
		app:take_events()
		click(app, "Try again")
		t.equal(google_acts(app), { { ["do"] = "sign_in", force_consent = true } })

		-- Waiting -> Paste callback.
		publish_google(app, {
			configured = true,
			sign_in = { state = "waiting", url = AUTH_URL_CANARY },
			accounts = json.decode("[]"),
		})
		click(app, "google-paste")
		app:type(CALLBACK_CANARY)
		app:key("Enter")
		t.equal(google_acts(app), { { ["do"] = "callback", url = CALLBACK_CANARY } })
		app:assert_layout_clean()

		-- Models placement: summary, switch between same-label accounts, sign out.
		app:open("models")
		owner(app, "Models")
		publish_google(app, {
			configured = true,
			sign_in = { state = "connected", account = "me@example.com" },
			accounts = {
				{ id = "acc-first", label = "me@example.com", signed_in = true, active = true },
				{ id = "acc-second", label = "me@example.com", signed_in = true, active = false },
				{ id = "acc-expired", label = "old@example.com", signed_in = false, active = false },
			},
		})
		app:take_events()
		app:assert_text("Runs use Google AI Ultra (me@example.com)")
		click(app, "Switch to me@example.com")
		t.equal(google_acts(app), { { ["do"] = "switch", account = "acc-second" } })

		click(app, "Sign out")
		t.equal(google_acts(app), { { ["do"] = "sign_out" } })
		app:assert_layout_clean()
	end
end)

t.screen("client_google_account_rejects_stale_wrong_provider_callback_and_hides_canary_from_phone", function(app)
	for _, width in { 390, 1440 } do
		app:fresh()
		app:resize(width, 900)
		app:open("models")
		publish_google(app, {
			configured = true,
			sign_in = {
				state = "waiting",
				url = AUTH_URL_CANARY,
				access_token = ACCESS_TOKEN_CANARY,
			},
			client_secret = CLIENT_SECRET_CANARY,
			accounts = {
				{ id = "acc-secret", label = "me@example.com", signed_in = true, active = true, access_token = ACCESS_TOKEN_CANARY },
				{ id = "acc-expired", label = "expired@example.com", signed_in = false, active = false },
			},
		})
		assert_no_canary(app, ACCESS_TOKEN_CANARY)
		assert_no_canary(app, CLIENT_SECRET_CANARY)
		assert_no_canary(app, AUTH_URL_CANARY)

		if app:root().platform == "phone" then
			for _, element in app:elements() do
				assert(not element.text:find("Sign in with Google", 1, true), "actual phone must not expose Google sign-in")
			end
		else
			app:open("client-setup-welcome")
			click(app, "Get started")
			click(app, "Google")
			owner(app, 'Setup(Plugin { plugin: "heiko-google", step: "sign-in" })')
			app:take_events()

			-- Switch away to ChatGPT and back: paste buffer must not submit stale callback.
			click(app, "google-paste")
			app:type(CALLBACK_CANARY)
			click(app, "ChatGPT")
			owner(app, 'Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })')
			click(app, "Google")
			owner(app, 'Setup(Plugin { plugin: "heiko-google", step: "sign-in" })')
			click(app, "google-paste")
			app:key("Enter")
			quiet(app)
			assert_no_canary(app, ACCESS_TOKEN_CANARY)
			assert_no_canary(app, CLIENT_SECRET_CANARY)
			assert_no_canary(app, AUTH_URL_CANARY)
			app:assert_layout_clean()
		end
	end
end)
