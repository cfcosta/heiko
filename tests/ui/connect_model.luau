-- The page that connects a model: in the first run, and under Models.
local t = require("heiko").test
local fixtures = require("fixtures")
local ui = require("ui")

local KEYS = "heiko-keys"
local SECRET = "sk-canary-connect-5518-never-leak"
local empty = fixtures.empty

local function publish(app, data)
	fixtures.publish_plugin(app, KEYS, "Model providers", {
		connected = data.connected or empty,
		found = data.found or empty,
		attempt = data.attempt,
	})
end

local function asked(app)
	return ui.plugin_actions(app, KEYS)
end

-- What a confirmed key asks of the host: once, and nothing else with it.
local function edited(app)
	local found = nil
	for _, event in app:take_events() do
		if event.EditKey then
			t.equal(found, nil, "one confirmation edits one key")
			found = event.EditKey
		end
	end
	return found
end

local function finish(app, request, failed)
	app:host_update({ PluginActionFinished = { plugin = KEYS, request = request, error = failed } })
end

for _, mode in { "desktop", "phone" } do
	t.screen(mode .. " first run connects a provider with a key", function(app)
		app:fresh()
		app[mode](app)
		ui.assert_default_root(app, "Setup(Connect)")
		publish(app, {})
		app:assert_text("45 providers, 1,401 models")
		app:assert_text("Connect at least one to continue.")
		app:assert_layout_clean()
		app:take_events()

		ui.click(app, "Groq, 3 models")
		t.equal(#app:take_events(), 0, "opening a form asks nothing")
		app:assert_text("The key stays on this computer.")
		ui.assert_not_visible(app, "xAI, 6 models")
		ui.click(app, "provider-key-input")
		app:type(SECRET)
		ui.assert_no_canary(app, SECRET)
		app:assert_layout_clean()
		ui.click_button(app, "Connect")
		local edit = assert(edited(app), "Connect sends the key")
		t.equal(edit.change.target, "provider")
		t.equal(edit.change.connect.to, { to = "provider", id = "groq", fields = {} })
		ui.assert_no_canary(app, SECRET)
	end)

	t.screen(mode .. " says why a key was refused and takes another", function(app)
		app:fresh()
		app[mode](app)
		publish(app, { attempt = { id = "groq", name = "Groq", error = "Groq did not accept this key." } })
		app:take_events()
		app:assert_text("Groq is not connected")
		app:assert_text("Groq did not accept this key.")
		app:assert_layout_clean()
		ui.click_button(app, "Try again")
		t.equal(asked(app), { { ["do"] = "dismiss" } })
		app:assert_visible("provider-key-input")
	end)
end

t.screen("what is on the computer connects with one click", function(app)
	app:fresh()
	publish(app, {
		found = {
			{ id = "anthropic", name = "Anthropic", place = { place = "variable", variable = "ANTHROPIC_API_KEY" } },
			{ id = "ollama", name = "Ollama", place = { place = "running", models = 1 } },
		},
	})
	app:take_events()
	app:assert_text("Found on this computer")
	app:assert_text("Key in your environment")
	app:assert_text("Running here, 1 model")
	ui.click(app, "Use Ollama")
	t.equal(asked(app), { { ["do"] = "use", id = "ollama" } })
	publish(app, { connected = { { id = "ollama", name = "Ollama", models = 1, address = "http://localhost:11434/v1" } } })
	app:assert_text("http://localhost:11434/v1")
	ui.assert_not_visible(app, "Use Ollama")
end)

t.screen("another address needs a name and an address but no key", function(app)
	app:fresh()
	publish(app, {})
	app:assert_text("Your own server")
	app:take_events()
	ui.click(app, "Add another address")
	ui.click_button(app, "Connect")
	t.equal(edited(app), nil)
	app:assert_text("Give it a name.")
	ui.click(app, "provider-first-input")
	app:type("Office")
	ui.click_button(app, "Connect")
	t.equal(edited(app), nil)
	app:assert_text("Enter its address.")
	ui.click(app, "provider-second-input")
	app:type("http://10.0.0.5:8080/v1")
	ui.click_button(app, "Connect")
	local edit = assert(edited(app), "a server needs no key")
	t.equal(edit.change.connect.to, { to = "server", name = "Office", address = "http://10.0.0.5:8080/v1" })
end)

t.screen("search finds a provider by a part of its name", function(app)
	app:fresh()
	publish(app, {})
	ui.click(app, "input-provider-search")
	app:type("FIRE")
	app:assert_visible("Fireworks AI, 84 models")
	ui.assert_not_visible(app, "Groq, 3 models")
	app:type(" nothing like it")
	app:assert_text("No provider has that name. Add it with “Another address”.")
	app:assert_layout_clean()
end)

t.screen("Models lists the providers in use and removes one", function(app)
	app:reset()
	app:open("client-models")
	ui.open_accounts(app)
	publish(app, {
		connected = {
			{ id = "groq", name = "Groq", models = 3 },
			{ id = "office", name = "Office", models = 1, address = "http://10.0.0.5:8080/v1" },
		},
	})
	app:take_events()
	app:assert_text("3 models")
	app:assert_text("http://10.0.0.5:8080/v1 · 1 model")
	ui.click(app, "Remove Groq")
	t.equal(asked(app), { { ["do"] = "remove", id = "groq" } })
	ui.click(app, "Add a provider")
	app:assert_route("Connect")
	app:assert_text("Add a provider")
	ui.click_button(app, "Back to models")
	app:assert_route("Models")
end)

-- However a person gets through the page, a key goes out only when they
-- confirm it, to the provider whose form is open, and is never drawn.
t.screen_property("a typed key reaches only the provider it was typed for", function(draw, app)
	local labels = { groq = "Groq, 3 models", xai = "xAI, 6 models", deepseek = "DeepSeek, 2 models" }
	local ids = { "groq", "xai", "deepseek" }
	app:fresh()
	if draw(t.gen.booleans()) then app:phone() else app:desktop() end
	publish(app, {})
	app:take_events()
	local open, typed, connected = nil, false, false
	for _ = 1, draw(t.gen.integers({ min = 1, max = 12 })) do
		local step = draw(t.gen.sampled_from(if open
			then { "type", "confirm", "type", "confirm", "cancel", "leave", "publish" }
			else { "open", "open", "leave", "publish" }))
		if step == "open" then
			open, typed = draw(t.gen.sampled_from(ids)), false
			ui.click(app, if open == "groq" and connected then labels.groq .. ", connected" else labels[open])
		elseif step == "type" then
			ui.click(app, "provider-key-input")
			app:type(SECRET)
			typed = true
		elseif step == "cancel" then
			ui.click(app, "provider-key-cancel")
			open = nil
		elseif step == "confirm" then
			app:take_events()
			ui.click(app, "provider-key-save")
			local edit = edited(app)
			t.equal(edit ~= nil, typed, "only a typed key is sent")
			if edit then
				t.equal(edit.change.connect.to, { to = "provider", id = open, fields = {} })
				finish(app, edit.request)
				open = nil
			end
		elseif step == "leave" then
			app:open("client-models")
			app:open("client-setup-connect")
			publish(app, {})
			app:take_events()
			open, connected = nil, false
		elseif step == "publish" then
			publish(app, { connected = { { id = "groq", name = "Groq", models = 3 } } })
			connected = true
		end
		ui.assert_no_canary(app, SECRET)
		t.equal(edited(app), nil, "nothing is sent without a confirmation")
		t.equal(ui.find_by_id(app, "provider-key-input") ~= nil, open ~= nil, step)
	end
end, { cases = 40 })
