-- Model settings, provider labels, and default model selection.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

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

local function publish(app, models, active, beta)
	app:seed_catalog({
		models = models,
		default_model = active,
		providers = {
			{ id = "Alpha", label = "Alpha", signed_in = true },
			{ id = "Beta", label = "Beta", signed_in = beta },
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

-- A phone's Models page had no room left for its models: the panels of the
-- providers that run a CLI on the computer filled it. They are not mounted
-- in the phone's layout, where nothing in them can be done, and stay on the
-- computer. The computer's phone preview keeps the accounts a person signs
-- in to there; a phone itself has none of them.
local cli_panels = { "Claude Code", "Antigravity" }
local account_cards = { "ChatGPT", "OpenRouter", "Google AI Ultra" }

t.screen("client_models_page phone mounts no CLI account panel and its first model is pressable", function(app)
	app:phone()
	app:open("client-models")
	publish(app, { first, second }, second.id, true)
	for _, panel in ipairs(cli_panels) do ui.assert_not_text(app, panel) end
	if app:root().platform ~= "phone" then
		for _, card in ipairs(account_cards) do app:assert_text(card) end
	end
	app:take_events()
	app:assert_hittable("Shared label · model-first")
	app:click("Shared label · model-first")
	local changes = ui.events(app, "SetDefaultModel")
	t.equal(#changes, 1)
	t.equal(changes[1].choice.model, "model-first")
	app:assert_layout_clean()
end)

t.screen("client_models_page desktop keeps the CLI account panels", function(app)
	app:desktop()
	app:open("client-models")
	if app:root().platform == "phone" then
		return
	end
	publish(app, { first, second }, second.id, true)
	for _, panel in ipairs(cli_panels) do app:assert_text(panel) end
	for _, card in ipairs(account_cards) do app:assert_text(card) end
	app:assert_hittable("Shared label · model-first")
	app:assert_layout_clean()
end)
