local t = require("heiko").test
local ui = require("ui")
local fixtures = require("fixtures")
local click, owner, quiet = ui.click, ui.assert_default_root, ui.quiet

local TOKEN_CANARY = "sk-chatgpt-secret-canary-ui-77410"
local AUTH_URL_CANARY = "https://auth.openai.com/oauth/authorize?redirect_uri=http://localhost:1455/auth/callback&code_challenge=secret-pkce-88201"
local CALLBACK_CANARY = "http://localhost:1455/auth/callback?code=synthetic-chatgpt-code"

local function publish_chatgpt(app, data)
	fixtures.publish_plugin(app, "heiko-chatgpt", "ChatGPT", data)
end

local function assert_no_canary(app, canary)
	for _, element in app:elements() do
		assert(not element.text:find(canary, 1, true), "sensitive ChatGPT value leaked in UI element")
	end
end

local function start_and_reopen(app, label)
	click(app, label)
	t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "sign_in", account = json.null, consent = false } })

	publish_chatgpt(app, {
		sign_in = { state = "waiting", url = AUTH_URL_CANARY },
		accounts = json.decode("[]"),
	})
	assert_no_canary(app, AUTH_URL_CANARY)
	click(app, "Open the page again")
	t.equal(app:take_open_urls(), { AUTH_URL_CANARY })
end

t.screen("client_chatgpt_account_three_states_switch_reauth_consent_and_cancel", function(app)
	for _, width in { 390, 1440 } do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-welcome")
		if app:root().platform == "phone" then
			return
		end

		publish_chatgpt(app, { sign_in = { state = "none" }, accounts = json.decode("[]") })
		click(app, "Get started")
		owner(app, 'Setup(Plugin(SetupPage { plugin: "heiko-chatgpt", step: "sign-in", at: Model }))')
		app:assert_text("Connect heiko to ChatGPT")
		app:take_events()

		-- Setup: Continue with ChatGPT uses consent=false; Waiting -> Cancel.
		local NULL = json.decode("null")
		start_and_reopen(app, "Continue with ChatGPT →")
		app:assert_text("Finish in your browser")
		click(app, "Cancel")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "cancel" } })

		-- Setup PlanDisabled: explicit Enable ChatGPT plan use sets consent=true;
		-- Use another account keeps consent=false.
		publish_chatgpt(app, {
			sign_in = { state = "plan_disabled", account = "alice@example.com" },
			accounts = json.decode("[]"),
		})
		app:assert_text("Allow heiko to use your plan")
		click(app, "Enable ChatGPT plan use")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "sign_in", account = NULL, consent = true } })
		click(app, "Use another account")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "sign_in", account = NULL, consent = false } })
		app:assert_layout_clean()

		-- Models placement: seed Plan, PlanDisabled, SignedOut; switch to second account,
		-- request reauth with consent=true and consent=false, then sign out.
		app:open("models")
		owner(app, "Models")
		ui.open_accounts(app)
		publish_chatgpt(app, { sign_in = { state = "none" }, accounts = json.decode("[]") })
		app:take_events()
		start_and_reopen(app, "Continue with ChatGPT")
		publish_chatgpt(app, {
			sign_in = { state = "none" },
			accounts = {
				{ id = "acc-plan", label = "work@example.com", state = "Plan", active = true },
				{ id = "acc-disabled", label = "personal@example.com", state = "PlanDisabled", active = false },
				{ id = "acc-out", label = "old@example.com", state = "SignedOut", active = false },
			},
		})
		app:take_events()
		app:assert_text("Runs use your ChatGPT plan")
		click(app, "Manage usage")
		t.equal(app:take_open_urls(), { "https://chatgpt.com/#settings/Usage" })

		click(app, "Switch to personal@example.com")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "switch", account = "acc-disabled" } })

		publish_chatgpt(app, {
			sign_in = { state = "none" },
			accounts = {
				{ id = "acc-plan", label = "work@example.com", state = "Plan", active = false },
				{ id = "acc-disabled", label = "personal@example.com", state = "PlanDisabled", active = true },
				{ id = "acc-out", label = "old@example.com", state = "SignedOut", active = false },
			},
		})
		app:assert_text("Plan use isn't enabled. Enable it to run tasks.")
		click(app, "Enable ChatGPT plan use")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "sign_in", account = NULL, consent = true } })

		publish_chatgpt(app, {
			sign_in = { state = "none" },
			accounts = {
				{ id = "acc-plan", label = "work@example.com", state = "Plan", active = false },
				{ id = "acc-disabled", label = "personal@example.com", state = "PlanDisabled", active = false },
				{ id = "acc-out", label = "old@example.com", state = "SignedOut", active = true },
			},
		})
		app:assert_text("Sign in again to run tasks.")
		click(app, "Sign in again")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "sign_in", account = NULL, consent = false } })

		click(app, "Sign out")
		t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "sign_out" } })
		app:assert_layout_clean()
	end
end)

t.screen("client_chatgpt_account_drops_stale_attempt_and_blocks_consent_escalation_or_callback_leak", function(app)
	for _, width in { 390, 1440 } do
		app:fresh()
		app:resize(width, 900)
		app:open("client-models")
		ui.open_accounts(app)
		publish_chatgpt(app, {
			sign_in = {
				state = "waiting",
				url = AUTH_URL_CANARY,
				token = TOKEN_CANARY,
			},
			accounts = {
				{ id = "acc-a", label = "alice@example.com", state = "PlanDisabled", active = true, access_token = TOKEN_CANARY },
				{ id = "acc-b", label = "bob@example.com", state = "SignedOut", active = false },
			},
		})
		assert_no_canary(app, TOKEN_CANARY)
		assert_no_canary(app, AUTH_URL_CANARY)

		if app:root().platform == "phone" then
			for _, element in app:elements() do
				assert(not element.text:find("Continue with ChatGPT", 1, true), "actual phone must not expose ChatGPT sign-in")
				assert(not element.text:find("Enable ChatGPT plan use", 1, true), "actual phone must not expose ChatGPT consent controls")
			end
		else
			-- The phone's layout has the accounts on a page of their own.
			owner(app, if width < 520 then "Accounts" else "Models")
			app:take_events()
			click(app, "chatgpt-callback")
			app:type(CALLBACK_CANARY)

			-- Switch active account during sign-in: pasted callback must not submit to old attempt.
			click(app, "Switch to bob@example.com")
			t.equal(ui.plugin_actions(app, "heiko-chatgpt"), { { ["do"] = "switch", account = "acc-b" } })
			publish_chatgpt(app, {
				sign_in = { state = "none" },
				accounts = {
					{ id = "acc-a", label = "alice@example.com", state = "PlanDisabled", active = false },
					{ id = "acc-b", label = "bob@example.com", state = "SignedOut", active = true },
				},
			})
			quiet(app)
			app:assert_text("Sign in again to run tasks.")
			assert_no_canary(app, TOKEN_CANARY)
			assert_no_canary(app, AUTH_URL_CANARY)
			assert_no_canary(app, CALLBACK_CANARY)
			app:assert_layout_clean()
		end
	end
end)
