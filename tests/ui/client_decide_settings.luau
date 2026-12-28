-- Decision service key page and safe usage summary (Models + KeyPage placements).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local assert_no_canary = ui.assert_no_canary
local click_button = ui.click_button

local SYNTHETIC_KEY = "ts-synthetic-canary-370-never-leak"
local INVALID_KEY = "bad key with spaces 370"

local function publish_decide(app, decide_data)
	local empty = json.decode("[]")
	local plugin_data = json.decode("{}")
	if decide_data ~= nil then
		plugin_data["heiko-decide"] = decide_data
	end
	app:host_update(fixtures.catalog({
		plugins = { { name = "heiko-decide", description = "TypeSafe", ui = true } },
		slots = empty,
		plugin_data = plugin_data,
	}))
end

local function configured_payload()
	return {
		status = "configured",
		stats = {
			model = "jev-1.13",
			requests = 4,
			input_tokens = 1800,
			spent = 0.0001,
			latency_p50_ms = 190,
			failed = 1,
		},
	}
end

local EXPECTED_STATS = "jev-1.13 · 4 requests · 1800 input tokens · p50 190 ms · 1 failed"

t.screen("client_decide_settings_navigates_saves_observes_and_forgets_from_models_and_deeplink", function(app)
	for _, layout in ipairs({ "desktop", "phone" }) do
		app:fresh()
		app[layout](app)
		app:open("client-models")
		ui.assert_default_root(app, "Models")
		ui.open_accounts(app)
		publish_decide(app, { status = "unconfigured" })
		app:assert_text("No key")
		app:assert_layout_clean()

		-- Save synthetic key from Models placement.
		app:take_events()
		click_button(app, "Add TypeSafe key")
		app:assert_hittable("decide-key-input")
		app:click("decide-key-input")
		app:type(SYNTHETIC_KEY)
		assert_no_canary(app, SYNTHETIC_KEY)
		click_button(app, "Save key")
		local models_save = ui.plugin_actions(app, "heiko-decide")
		t.equal(#models_save, 1, layout .. ": Models save emits one PluginAct")
		t.equal(models_save[1]["do"], "key")
		t.equal(models_save[1].key, SYNTHETIC_KEY)
		assert_no_canary(app, SYNTHETIC_KEY)

		-- Observe configured status and safe usage summary line on Models.
		publish_decide(app, configured_payload())
		app:assert_text("Key saved")
		app:assert_text(EXPECTED_STATS)
		app:assert_layout_clean()

		-- Forget from Models placement.
		app:take_events()
		click_button(app, "Remove")
		local models_forget = ui.plugin_actions(app, "heiko-decide")
		t.equal(#models_forget, 1, layout .. ": Models forget emits one PluginAct")
		t.equal(models_forget[1]["do"], "key")
		t.equal(models_forget[1].key, json.null)

		-- Navigate to the dedicated TypeSafe key page and repeat lifecycle.
		click_button(app, "Open key page")
		ui.assert_default_root(app, 'Plugin { plugin: "heiko-decide", page: "key", params: {} }')
		publish_decide(app, { status = "unconfigured" })
		app:assert_text("TypeSafe key")
		app:assert_text("No key")
		app:assert_layout_clean()

		app:take_events()
		click_button(app, "Add TypeSafe key")
		app:assert_hittable("decide-key-input")
		app:click("decide-key-input")
		app:type(SYNTHETIC_KEY)
		assert_no_canary(app, SYNTHETIC_KEY)
		click_button(app, "Save key")
		local keypage_save = ui.plugin_actions(app, "heiko-decide")
		t.equal(keypage_save, models_save, layout .. ": KeyPage and Models emit identical save op")
		assert_no_canary(app, SYNTHETIC_KEY)

		publish_decide(app, configured_payload())
		app:assert_text("Key saved")
		app:assert_text(EXPECTED_STATS)
		app:assert_layout_clean()

		app:take_events()
		click_button(app, "Remove")
		local keypage_forget = ui.plugin_actions(app, "heiko-decide")
		t.equal(keypage_forget, models_forget, layout .. ": KeyPage and Models emit identical forget op")
	end
end)

t.screen("client_decide_settings_rejects_scope_change_stale_success_invalid_and_unreadable_key", function(app)
	app:desktop()
	app:open("client-models")
	ui.assert_default_root(app, "Models")
	ui.open_accounts(app)
	publish_decide(app, { status = "unconfigured" })

	-- Invalid key is rejected without leaking the input or emitting PluginAct.
	app:take_events()
	click_button(app, "Add TypeSafe key")
	app:click("decide-key-input")
	app:type(INVALID_KEY)
	assert_no_canary(app, INVALID_KEY)
	click_button(app, "Save key")
	t.equal(#ui.plugin_actions(app, "heiko-decide"), 0, "invalid key must not emit PluginAct")
	app:assert_text("Enter a valid TypeSafe key without spaces or control characters.")
	assert_no_canary(app, INVALID_KEY)

	-- Scope change before confirm cancels key entry without emitting PluginAct.
	app:click("decide-key-input")
	app:type(SYNTHETIC_KEY)
	assert_no_canary(app, SYNTHETIC_KEY)
	click_button(app, "Open key page")
	ui.assert_default_root(app, 'Plugin { plugin: "heiko-decide", page: "key", params: {} }')
	t.equal(#ui.plugin_actions(app, "heiko-decide"), 0, "navigating away before confirm must not emit PluginAct")
	assert_no_canary(app, SYNTHETIC_KEY)
	ui.assert_not_hittable(app, "decide-key-input", "key input must close across scope change")

	-- Unreadable (missing or malformed) status disables all key operations and never auto-replaces.
	local function unreadable(bad_data)
		publish_decide(app, bad_data)
		app:assert_text("Status unavailable")
		ui.assert_not_text(app, "Add TypeSafe key", "unreadable state must disable key entry")
		ui.assert_not_text(app, "Remove", "unreadable state must disable forget")
		ui.assert_not_hittable(app, "decide-key-input", "unreadable state must not mount key input")
		t.equal(#ui.plugin_actions(app, "heiko-decide"), 0, "unreadable state must not auto-replace key")
		app:assert_layout_clean()
	end
	unreadable(nil)
	unreadable({ status = "corrupt" })
	unreadable({ status = "configured", stats = "corrupt" })
	unreadable({ status = "configured" })
	local managed = configured_payload()
	managed.status = "provided"
	publish_decide(app, managed)
	app:assert_text("Host provided")
	app:assert_text(EXPECTED_STATS)
	ui.assert_not_text(app, "Remove", "a supplied service has no editable key")
	ui.assert_not_text(app, "Add TypeSafe key", "a supplied service accepts no local key")
end)
