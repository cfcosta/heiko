-- Model settings, provider labels, and default model selection.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")

t.screen("Models shows provider and model labels", function(app)
	app:desktop()
	app:open("models")
	app:assert_layout_clean()
	app:assert_text("Models")
	app:assert_text("ChatGPT plan")
	app:assert_text("gpt-")
end)

t.screen("models screen activates a model and emits SetDefaultModel", function(app)
	app:desktop()
	app:open("models")
	app:assert_layout_clean()

	local target = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and (string.find(el.id, "model-gpt-", 1, true) or string.find(string.lower(el.text), "gpt-", 1, true)) then
			target = el
			break
		end
	end
	t.equal(target ~= nil, true, "models screen lists clickable models")

	app:take_events()
	app:click(target.id)
	local events = app:take_events()
	local changed = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			changed = true
		end
	end
	t.equal(changed, true, "clicking a model on Models screen emits SetDefaultModel")
	app:assert_layout_clean()
end)

local first = { id = "model-first", name = "Shared label", provider = "Alpha" }
local second = { id = "model-second", name = "Shared label", provider = "Beta" }

local function publish(app, models, active, beta, connected)
	app:seed_catalog({
		models = models,
		default_model = active,
		chatgpt_connected = connected,
		providers = {
			{ id = "Alpha", label = "Alpha", signed_in = true, supports_infer = true },
			{ id = "Beta", label = "Beta", signed_in = beta, supports_infer = true },
		},
	})
end

local function choose_second(app)
	app:take_events()
	app:assert_hittable("Shared label · model-second")
	app:click("Shared label · model-second")
	local changes = ui.events(app, "SetDefaultModel")
	t.equal(#changes, 1)
	t.equal(changes[1].choice.model, "model-second")
	t.equal(changes[1].catalog_provider, "Beta")
end

for _, layout in ipairs({"desktop", "phone"}) do
	t.screen("client_models_page " .. layout .. " selects the exact updated row", function(app)
		app[layout](app)
		app:open("client-models")
		publish(app, { first, second }, first.id, true)
		app:assert_text("Alpha · 200k context · Active model")
		app:take_events()
		app:click("Refresh models")
		t.equal(app:take_events(), {"RefreshModels"})
		publish(app, { second, first }, first.id, true)
		choose_second(app)
		app:assert_text("Alpha · 200k context · Active model")
		publish(app, { second, first }, second.id, true)
		app:assert_text("Beta · 200k context · Active model")
		ui.assert_not_text(app, "Alpha · 200k context · Active model")
		app:assert_layout_clean()
	end)

	t.screen("client_models_page " .. layout .. " reports a denied choice and removes unavailable rows", function(app)
		app[layout](app)
		app:open("client-models")
		publish(app, { first, second }, first.id, true)
		choose_second(app)
		app:host_update({ Alert = { title = "The selected model is no longer available", message = "internal details" } })
		app:assert_text("The selected model is no longer available")
		app:assert_text("Alpha · 200k context · Active model")
		ui.assert_not_text(app, "internal details")

		app:take_events()
		publish(app, { first, second }, first.id, false)
		ui.assert_not_hittable(app, "Shared label · model-second")
		publish(app, { first }, first.id, true)
		ui.assert_not_hittable(app, "Shared label · model-second")
		for _, event in ipairs(app:take_events()) do t.equal(event.SetDefaultModel, nil) end
	end)
end

-- A phone's Models page had no room left for its models: the accounts
-- filled it, and the page does not scroll. In the phone's layout the models
-- come first and the accounts are on a page of their own, behind one row.
-- The panels of the providers that run a CLI on the computer are mounted on
-- neither, where nothing in them can be done. A wider window keeps the
-- accounts beside the models, those panels among them.
local cli_panels = { "Claude Code", "Antigravity" }
local account_cards = { "ChatGPT", "OpenRouter", "Google AI Ultra" }
-- What a ChatGPT account that is signed in, with a second account, shows:
-- the tallest state of its card.
local signed_in = { "Runs use your ChatGPT plan", "you@work.example" }

local function assert_no_account(app)
	for _, panel in ipairs(cli_panels) do ui.assert_not_text(app, panel) end
	for _, card in ipairs(account_cards) do ui.assert_not_text(app, card) end
	for _, line in ipairs(signed_in) do ui.assert_not_text(app, line) end
end

-- The models the app and its plugins use are a card among the accounts.
local app_models = "App & plugin models"

t.screen("client_models_page phone shows its models first with the accounts behind one row", function(app)
	app:phone()
	app:open("client-models")
	publish(app, { first, second }, second.id, true, true)
	assert_no_account(app)
	if app:root().platform ~= "phone" then ui.assert_not_text(app, app_models) end
	app:take_events()
	app:assert_hittable("Shared label · model-first")
	app:click("Shared label · model-first")
	local changes = ui.events(app, "SetDefaultModel")
	t.equal(#changes, 1)
	t.equal(changes[1].choice.model, "model-first")
	app:assert_layout_clean()

	if app:root().platform == "phone" then
		-- A phone itself has no account to sign in to, and so no row.
		ui.assert_not_text(app, "accounts and providers")
		return
	end

	publish(app, { first, second }, first.id, true, true)
	app:assert_text("Alpha · 200k context · Active model")
	app:assert_text("accounts and providers")
	ui.click_button(app, "Accounts")
	ui.assert_default_root(app, "Accounts")
	for _, card in ipairs(account_cards) do app:assert_text(card) end
	for _, line in ipairs(signed_in) do app:assert_text(line) end
	app:assert_text(app_models)
	for _, panel in ipairs(cli_panels) do ui.assert_not_text(app, panel) end
	ui.assert_not_hittable(app, "Shared label · model-first")
	t.equal(ui.events(app, "SetDefaultModel"), {})

	ui.click_button(app, "Back")
	ui.assert_default_root(app, "Models")
	assert_no_account(app)
	app:assert_text("Alpha · 200k context · Active model")
	app:assert_hittable("Shared label · model-second")
	app:assert_layout_clean()
end)

t.screen("client_models_page desktop keeps the accounts and the CLI panels beside its models", function(app)
	app:desktop()
	app:open("client-models")
	if app:root().platform == "phone" then
		return
	end
	publish(app, { first, second }, second.id, true, true)
	for _, panel in ipairs(cli_panels) do app:assert_text(panel) end
	for _, card in ipairs(account_cards) do app:assert_text(card) end
	for _, line in ipairs(signed_in) do app:assert_text(line) end
	app:assert_text(app_models)
	ui.assert_not_text(app, "accounts and providers")
	app:assert_hittable("Shared label · model-first")
	app:assert_layout_clean()
end)

for _, layout in { "desktop", "short", "narrow", "phone" } do
	t.screen("client_inference_picker " .. layout .. " resets app and plugin choices independently", function(app)
		if layout == "narrow" then app:resize(920, 640)
		elseif layout == "short" then app:resize(1100, 640)
		else app[layout](app) end
		app:open("client-models")
		local catalog = fixtures.catalog()
		local models = catalog.Catalog.models
		models.access = {
			label = "Alpha", signed_in = true,
			providers = { { id = "alpha", label = "Alpha", signed_in = true, supports_infer = true } },
		}
		models.options = { {
			id = "atlas", name = "Atlas", context = 200000, reasoning = false,
			provider = "alpha", provider_label = "Alpha", efforts = fixtures.empty, speeds = fixtures.empty,
		} }
		models.infer_plugins = {
			{ id = "heiko-notes", title = "Notes" },
			{ id = "heiko-memory", title = "Memory" },
			{ id = "memory", title = "Memory" },
		}
		app:host_update(catalog)
		if (layout == "narrow" or layout == "phone") and app:root().platform ~= "phone" then
			ui.click_button(app, "Accounts")
		end

		ui.assert_not_text(app, "heiko-notes")
		app:assert_text("Memory · heiko-memory")
		app:assert_text("Memory · memory")

		local function choose(current, option)
			app:take_events()
			for _, label in { current, option } do
				app:scroll_into_view(assert(ui.button_id(app, label), label))
				ui.click_button(app, label)
			end
			t.equal(#app:take_events(), 1, "one settings change")
		end

		choose("Background model: Automatic", "Off")
		choose("Notes: App default (Off)", "Atlas")
		ui.assert_button_hittable(app, "Notes: Atlas")
		choose("Background model: Off", "Automatic")
		ui.assert_button_hittable(app, "Background model: Automatic")
		choose("Notes: Atlas", "App default (Automatic)")
		ui.assert_button_hittable(app, "Notes: App default (Automatic)")
		if layout == "narrow" then ui.click_button(app, "Back to models") end
		if layout ~= "phone" then app:assert_hittable("Atlas · atlas") end
		app:assert_layout_clean()
	end)
end

-- A provider that is set up on the computer and cannot run there (turned
-- off, or its configured binary missing or not executable) keeps its models
-- on the list, off, with why in its own words: on the computer and on a
-- phone, which is sent the same list. Pressing one picks nothing.
local reasons = {
	"Disabled",
	"Configured binary `/opt/claude` was not found",
	"Configured binary `/opt/claude` is not executable",
}

for _, layout in ipairs({ "desktop", "phone" }) do
	for _, reason in ipairs(reasons) do
		t.screen("client_models_page " .. layout .. " lists a provider that cannot run with its reason: " .. reason, function(app)
			app[layout](app)
			app:open("client-models")
			app:seed_catalog({
				models = { first },
				default_model = first.id,
				providers = {
					{ id = "Alpha", label = "Alpha", signed_in = true, supports_infer = true },
					{ id = "cli", label = "signed out", signed_in = false, supports_infer = false },
				},
				unready = {
					{
						id = "cli",
						label = "Some CLI",
						reason = reason,
						models = { {
							id = "cli/sonnet", name = "Sonnet", context = 200000, reasoning = false,
							provider = "cli", provider_label = "Some CLI",
							efforts = json.decode("[]"), speeds = json.decode("[]"),
						} },
					},
				},
			})
			app:assert_text("Alpha · 200k context · Active model")
			app:assert_text("Sonnet · cli/sonnet")
			app:assert_text("Some CLI · " .. reason)
			ui.assert_not_text(app, "Some CLI · 200k context")

			app:take_events()
			ui.assert_not_hittable(app, "Sonnet · cli/sonnet")
			pcall(function() app:click("Sonnet · cli/sonnet") end)
			t.equal(app:take_events(), {})
			app:assert_text("Alpha · 200k context · Active model")
			app:assert_hittable("Shared label · model-first")
			app:assert_layout_clean()
		end)
	end
end
