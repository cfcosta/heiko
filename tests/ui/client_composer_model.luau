-- Ported model, effort, and conditional speed menus for one composer.
local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function absent(app, id)
	for _, el in ipairs(app:elements()) do
		t.equal(el.id == id, false, id .. " must be absent")
	end
end

local function element_text(app, id)
	local el = assert(ui.find_by_id(app, id), "missing " .. id)
	return el.text
end

local function last_default_model(events)
	local choice = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			choice = ev.SetDefaultModel.choice
		end
	end
	return choice
end

local function single_new_run(events)
	local found = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			table.insert(found, ev.NewRun)
		end
	end
	t.equal(#found, 1, "expected exactly one NewRun event")
	return found[1]
end

local function seed_models(app, default_model, models)
	app:seed_catalog({
		signed_in = true,
		chatgpt_connected = true,
		pull_requests = true,
		default_model = default_model,
		models = models,
		owners = fixtures.owners({
			{ id = "personal", name = "Alpha" },
		}),
		repos = { { name = "acme/api" } },
	})
end

t.screen("client_composer_model_selection_submit_retry_and_resize", function(app)
	app:desktop()
	seed_models(app, "gpt-6.2-sol", {
		{ id = "gpt-6.2-sol", provider = "ChatGPT", speeds = { "fast", "ultrafast" } },
		{ id = "gpt-6.2-astra", provider = "ChatGPT", speeds = { "fast" } },
		{ id = "gpt-6.2-luna", provider = "ChatGPT" },
	})
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")
	ui.click_button(app, "New run")
	app:assert_route("NewRun")

	-- Select model, effort, and speed; verify exact SetDefaultModel payloads.
	app:take_events()
	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-astra")
	local after_model = last_default_model(app:take_events())
	t.equal(after_model ~= nil, true)
	t.equal(after_model.model, "gpt-6.2-astra")
	t.equal(after_model.effort, "medium")

	app:click("composer-effort-picker")
	app:click("pick-effort-high")
	local after_effort = last_default_model(app:take_events())
	t.equal(after_effort ~= nil, true)
	t.equal(after_effort.model, "gpt-6.2-astra")
	t.equal(after_effort.effort, "high")

	app:click("composer-speed-picker")
	absent(app, "pick-speed-ultrafast")
	app:click("pick-speed-fast")
	local after_speed = last_default_model(app:take_events())
	t.equal(after_speed ~= nil, true)
	t.equal(after_speed.model, "gpt-6.2-astra")
	t.equal(after_speed.effort, "high")
	t.equal(after_speed.speed, "fast")

	-- Resize to phone and verify triggers stay visible, hittable, and layout-clean.
	app:phone()
	app:assert_hittable("composer-model-picker")
	app:assert_hittable("composer-effort-picker")
	app:assert_hittable("composer-speed-picker")
	app:assert_layout_clean()

	-- Submit NewRun with exact { model, effort, speed }.
	app:click("composer-input")
	app:type("review")
	app:take_events()
	app:click("composer-submit")
	local started = single_new_run(app:take_events())
	t.equal(started.prompt, "review")
	t.equal(started.model.model, "gpt-6.2-astra")
	t.equal(started.model.effort, "high")
	t.equal(started.model.speed, "fast")

	-- Fail the launch, resize back to desktop, change defaults, and retry: frozen choice wins.
	app:host_update({ LaunchFailed = { request = started.request, error = "offline" } })
	app:desktop()
	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-luna")
	app:click("composer-effort-picker")
	app:click("pick-effort-low")
	app:take_events()

	ui.click_button(app, "Retry", 244)
	local retried = single_new_run(app:take_events())
	t.equal(retried.model.model, "gpt-6.2-astra")
	t.equal(retried.model.effort, "high")
	t.equal(retried.model.speed, "fast")
end)

t.screen("client_composer_model_default_effort_and_single_speed_visibility", function(app)
	app:desktop()
	seed_models(app, "gpt-6.2-luna", {
		{ id = "gpt-6.2-luna", provider = "ChatGPT" },
		{ id = "gpt-6.2-sol", provider = "ChatGPT", speeds = { "fast", "ultrafast" } },
	})
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")
	ui.click_button(app, "New run")
	app:assert_route("NewRun")

	-- Default effort is medium, and single-speed model hides speed picker completely.
	t.equal(element_text(app, "composer-effort-picker"), "medium")
	absent(app, "composer-speed-picker")
	app:assert_layout_clean()

	-- Switching to a multi-speed model reveals speed picker; switching back hides it again.
	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-sol")
	app:assert_visible("composer-speed-picker")
	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-luna")
	absent(app, "composer-speed-picker")
end)

t.screen("client_composer_model_catalog_refresh_and_stale_event_rejected", function(app)
	app:desktop()
	seed_models(app, "gpt-6.2-sol", {
		{ id = "gpt-6.2-sol", provider = "ChatGPT", speeds = { "fast" } },
		{ id = "gpt-6.2-removed", provider = "ChatGPT" },
	})
	app:host_update({ History = json.decode("[]") })
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")
	ui.click_button(app, "New run")
	app:assert_route("NewRun")

	-- Open model menu while gpt-6.2-removed is present, then refresh catalog removing it.
	app:click("composer-model-picker")
	app:assert_visible("pick-model-gpt-6.2-removed")
	app:take_events()

	seed_models(app, "gpt-6.2-sol", {
		{ id = "gpt-6.2-sol", provider = "ChatGPT" },
	})
	absent(app, "pick-model-gpt-6.2-removed")
	absent(app, "composer-speed-picker")
	t.equal(last_default_model(app:take_events()), nil)
	app:assert_layout_clean()
end)

t.screen("composer ignores offline and ambiguous models during selection and launch", function(app)
	app:desktop()
	app:seed_catalog({
		signed_in = true,
		default_model = "offline",
		providers = {
			{ id = "Alpha", label = "Alpha", signed_in = false },
			{ id = "Beta", label = "Beta", signed_in = true },
		},
		models = {
			{ id = "offline", provider = "Alpha", speeds = { "fast" } },
			{ id = "shared", provider = "Alpha" },
			{ id = "shared", provider = "Beta" },
			{ id = "ready", provider = "Beta" },
		},
		owners = fixtures.owners({ { id = "personal", name = "Personal" } }),
	})
	app:open("client-new-run")
	t.equal(element_text(app, "composer-model-picker"), "ready")
	absent(app, "composer-speed-picker")
	app:click("composer-model-picker")
	app:assert_visible("pick-model-ready")
	absent(app, "pick-model-offline")
	absent(app, "pick-model-shared")
	app:click("composer-model-picker")
	app:click("composer-input")
	app:type("Review the issue")
	app:take_events()
	app:click("composer-submit")
	t.equal(single_new_run(app:take_events()).model.model, "ready")
end)
