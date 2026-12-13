-- Model settings, provider labels, and default model selection.
local heiko = require("heiko")
local t = heiko.test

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
		if el.kind == "button" and string.find(el.text, "gpt-", 1, true) then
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
	local changes = {}
	for _, event in ipairs(app:take_events()) do
		if event.SetDefaultModel then table.insert(changes, event.SetDefaultModel) end
	end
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
		t.equal(pcall(function() app:assert_text("Alpha · 200k context · Active model") end), false)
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
		t.equal(pcall(function() app:assert_text("internal details") end), false)

		app:take_events()
		publish(app, { first, second }, first.id, false)
		t.equal(pcall(function() app:assert_hittable("Shared label · model-second") end), false)
		publish(app, { first }, first.id, true)
		t.equal(pcall(function() app:assert_hittable("Shared label · model-second") end), false)
		for _, event in ipairs(app:take_events()) do t.equal(event.SetDefaultModel, nil) end
	end)
end
