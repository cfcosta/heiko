local t = require("heiko").test
local ui = require("ui")
local name = "daily-review"

local press = ui.click_button

local function seed_models(app)
	app:seed_catalog({
		projects = { { id = "heiko-agent", name = "Heiko" } },
		models = { { id = "gpt-6.2-sol" } },
		default_model = "gpt-6.2-sol",
	})
end

local function open_form(app)
	app:agent_form("open")
	app:agent_form("catalog")
	app:assert_visible("New agent")
end

local function focus(app, label)
	local field = app:agent_form("field", { label = label })
	app:assert_hittable(field)
	app:click(field)
end

local function type_into(app, label, value)
	focus(app, label)
	app:type(value)
end

local function start_and_confirm(app, caption)
	press(app, caption or "Start it")
	app:assert_text("Starting it")
	local pending = app:agent_form("review")
	t.equal(#pending, 1)
	t.equal(pending[1].request.method, "create")
	local id = pending[1].request.id
	local control = "effect-confirm-" .. id
	app:assert_hittable(control)
	app:click(control)
	local decisions = app:agent_form("decision")
	t.equal(#decisions, 1)
	t.equal(decisions[1].id, id)
	t.equal(decisions[1].confirmed, true)
	return pending[1]
end

local function publish(app, only_catalog)
	app:agent_form("catalog", {
		agents = {
			{ name = name, repository = name, project = "proj", chat = "agent-run" },
		},
	})
	if not only_catalog then
		app:seed_run({ project = "proj", id = "agent-run", agent = name, repo = name, title = "Daily review" })
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, first in ipairs({ "reply", "catalog" }) do
		t.screen("#165 " .. mode .. " open a created agent with " .. first .. " first", function(app)
			app:agent_form("window", { window = mode .. "-" .. first })
			app[mode](app)
			seed_models(app)
			open_form(app)
			type_into(app, "Name", name)
			type_into(app, "What it should do", "review changes")
			local pending = start_and_confirm(app)
			t.equal(pending.request.arguments.name, name)
			local request = pending.request.id
			if first == "catalog" then publish(app) end
			t.equal(type(request), "string")
			t.equal(app:agent_form("reply", { id = request, repository = name }), true)
			if first == "reply" then publish(app) end
			app:assert_route('Run(RunId("agent-run"))')
			t.equal(app:agent_form("reply", { id = request, repository = name }), false)
			app:assert_route('Run(RunId("agent-run"))')
			open_form(app)
			type_into(app, "Name", "second-agent")
			type_into(app, "What it should do", "check releases")
			local second = start_and_confirm(app)
			t.equal(second.request.arguments.name, "second-agent")
			t.equal(second.request.id == request, false)
		end)
	end
end

t.screen_property("#165 creation changes only on the matching operation and run", function(draw, app)
	local g = t.gen
	local outcome = draw(g.sampled_from({ "accepted", "cancelled", "rejected" }))
	local order = draw(g.sampled_from({ "reply before data", "run before catalog", "catalog before run" }))
	app:agent_form("window", { window = outcome .. "-" .. order })
	if draw(g.booleans()) then app:phone() else app:desktop() end
	seed_models(app)
	open_form(app)
	type_into(app, "Name", name)
	type_into(app, "What it should do", "review changes")
	local pending = start_and_confirm(app)
	local request = pending.request.id
	t.equal(type(request), "string")
	local function run()
		app:seed_run({ project = "proj", id = "agent-run", agent = name, repo = name, title = "Daily review" })
	end
	app:seed_run({ project = "heiko-agent", id = "unrelated-run", title = "Unrelated" })
	app:desktop()
	app:assert_text("Starting it")

	if outcome == "cancelled" then
		press(app, "Cancel")
		local route = app:route()
		publish(app)
		t.equal(app:agent_form("reply", { id = request, repository = name }), false)
		app:assert_route(route)
		open_form(app)
		type_into(app, "What it should do", "review changes")
		assert(ui.button_id(app, "Start it") ~= nil)
		return
	end
	if outcome == "rejected" then
		t.equal(app:agent_form("reply", { id = request }), true)
		app:assert_text("The agent could not be started.")
		local retry = start_and_confirm(app, "Try again")
		t.equal(retry.request.arguments.name, name)
		t.equal(retry.request.id == request, false)
		t.equal(app:agent_form("reply", { id = request, repository = name }), false)
		app:assert_text("Starting it")
		request = retry.request.id
	end

	local keep_draft = draw(g.booleans())
	if keep_draft then
		type_into(app, "What it should do", " plus tests")
	end
	if order == "reply before data" then
		t.equal(app:agent_form("reply", { id = request, repository = name }), true)
		app:assert_text("Waiting for its conversation")
		publish(app)
	elseif order == "run before catalog" then
		run()
		publish(app, true)
		app:assert_text("Starting it")
		t.equal(app:agent_form("reply", { id = request, repository = name }), true)
	else
		publish(app, true)
		t.equal(app:agent_form("reply", { id = request, repository = name }), true)
		app:assert_text("Waiting for its conversation")
		run()
	end
	app:assert_route('Run(RunId("agent-run"))')
	t.equal(app:agent_form("reply", { id = request, repository = name }), false)
	app:assert_route('Run(RunId("agent-run"))')
	open_form(app)
	if keep_draft then
		app:assert_text("plus tests")
	else
		t.equal(ui.button_id(app, "Start it"), nil)
	end
end, { cases = 16 })
