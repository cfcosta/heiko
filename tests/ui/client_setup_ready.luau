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

t.screen("client_setup_ready retries the exact clone and starts the queued task in the intended project once", function(app)
	for _, width in {390, 1440} do
		start(app, width)
		clone(app, "team/api", {Failed = "offline"})
		cloning(app, "team/web")
		app:assert_text("offline")
		app:assert_text("Fetching objects")
		click(app, "setup-first-task")
		app:type("review retry policy")
		if width == 390 then app:key("enter") else click(app, "Start run") end
		app:assert_text("Waiting: team/api did not clone. Retry the clone; your task is kept.")
		app:assert_text("review retry policy")
		t.equal(launches(app), {})

		click(app, "Retry clone")
		t.equal(app:take_events(), {{CloneRepos = {repos = {"team/api"}, into = {New = "fresh"}}}})
		ui.assert_not_hittable(app, "Retry clone")
		app:assert_text("Starts once team/api finishes cloning.")
		clone(app, "team/web", "Ready", "web")
		clone(app, "team/web", "Ready", "web")
		clone(app, "team/api", "Ready", "foreign")
		app:assert_route("Setup(Ready)")
		app:assert_text("review retry policy")
		t.equal(launches(app), {})

		clone(app, "team/api", "Ready", "api")
		app:assert_route("NewRun")
		local started = launches(app)
		t.equal(#started, 1)
		t.equal(started[1].project, "p-fresh")
		t.equal(started[1].prompt, "review retry policy")
		t.equal(started[1].model.model, "gpt-6.2-sol")
		assert(type(started[1].request) == "string" and #started[1].request > 0)
		clone(app, "team/api", "Ready", "api")
		t.equal(launches(app), {})

		app:open("client-setup-ready-fixture")
		cloning(app, "team/api")
		click(app, "setup-first-task")
		app:type("next exact task")
		click(app, "Start run")
		app:host_update({LaunchFailed = {request = started[1].request, error = "late previous request"}})
		app:assert_route("Setup(Ready)")
		app:assert_text("next exact task")
		t.equal(launches(app), {})
		click(app, "Skip to app")
		clone(app, "team/api", "Ready", "api")
		t.equal(launches(app), {})
		app:assert_route("NewRun")
	end
end)

t.screen("client_setup_ready editing a pending prompt disarms it until Start is activated again", function(app)
	for _, width in {390, 1440} do
		start(app, width)
		cloning(app, "team/api")
		cloning(app, "team/web")
		click(app, "setup-first-task")
		app:type("draft task")
		app:key("enter")
		app:assert_text("Starts once team/api finishes cloning.")
		t.equal(launches(app), {})
		app:type(" revised")
		app:assert_text("draft task revised")
		clone(app, "team/api", "Ready", "api")
		clone(app, "team/web", "Ready", "web")
		app:assert_route("Setup(Ready)")
		t.equal(launches(app), {})
		click(app, "Start run")
		local started = launches(app)
		t.equal(#started, 1)
		t.equal(started[1].project, "p-fresh")
		t.equal(started[1].prompt, "draft task revised")
		app:assert_route("NewRun")
	end
end)
