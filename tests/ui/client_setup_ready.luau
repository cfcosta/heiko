local t = require("heiko").test
local ui = require("ui")
local click = ui.click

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

local function start(app, width)
	app:fresh()
	app:resize(width, 900)
	app:open("client-setup-ready-fixture")
	app:seed_catalog({
		signed_in = true,
		pull_requests = true,
		models = {{id = "gpt-6.2-sol", provider = "openai"}},
		projects = {
			{id = "p-fresh", name = "fresh", repos = {"api", "web"}},
			{id = "p-other", name = "other", repos = {"foreign"}},
		},
	})
	ui.assert_default_root(app, "Setup(Ready)")
	assert_stage(app, "Ready")
	app:take_events()
end

local function clone(app, name, state, id)
	app:host_update({Setup = {Clone = {name = name, state = state, id = id}}})
end

local function cloning(app, name)
	clone(app, name, {Cloning = {share = 0.4, detail = "Fetching objects"}})
end

local function launches(app)
	return ui.events(app, "NewRun")
end

t.screen("client_setup_ready retries the exact clone without scheduling a run", function(app)
	for _, width in {390, 1440} do
		start(app, width)
		clone(app, "team/api", {Failed = "offline"})
		cloning(app, "team/web")
		app:assert_text("offline")
		app:assert_text("Fetching objects")
		click(app, "Retry clone")
		t.equal(app:take_events(), {{CloneRepos = {repos = {"team/api"}, into = {New = "fresh"}}}})
		ui.assert_not_hittable(app, "Retry clone")
		clone(app, "team/web", "Ready", "web")
		click(app, "Skip to app")
		clone(app, "team/api", "Ready", "api")
		clone(app, "team/api", "Ready", "api")
		app:assert_route("NewRun")
		t.equal(launches(app), {})
	end
end)
