local t = require("heiko").test
local plugin = "heiko-agents"
local prefix = "plugin-input-heiko-agents-new-agent-"
local name = "daily-review"

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function publish(app, explicit, only_catalog)
	local list = json.decode("[]")
	local agent = {
		name = name, purpose = "review changes", status = { state = "working" },
		triggers = list, versions = list, used_today = 0, cap_today = 250000, queued = 0,
		model = "gpt-6.2-sol", effort = "medium", chat = if explicit == false then nil else "agent-run",
	}
	app:host_update({ Catalog = {
		agent = "coder", plugins = { { name = plugin, description = "Agents", ui = true } },
		repos = list, open_projects = { "heiko-agent" }, closed_runs = list,
		store = { path = "", size = "", sample_query = "" }, pull_requests = false,
		checkout = "Unknown", plugin_data = { [plugin] = { agents = { agent } } },
		plugin_settings = { [plugin] = { daily_cap = 314159 } },
		models = { options = list, settings = { hidden = list }, agents = list,
			access = { label = "ChatGPT", signed_in = true } },
		projects = {
			{ id = "heiko-agent", name = "heiko-agent", repos = list },
			{ id = "proj", name = name, repos = list, plugins = { [plugin] = { agent = name } } },
		},
	} })
	if not only_catalog then
		app:seed_run({ project = "proj", id = "agent-run", title = "Daily review" })
	end
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, first in ipairs({ "reply", "catalog" }) do
		t.screen("#165 " .. mode .. " open a created agent with " .. first .. " first", function(app)
			app[mode](app)
			app:open("agents")
			click(app, "New agent")
			click(app, prefix .. "name.draft")
			app:type(name)
			click(app, prefix .. "purpose.draft")
			app:type("review changes")
			app:take_events()
			click(app, "Start it")
			local creates = 0
			local request
			for _, e in ipairs(app:take_events()) do
				if e.PluginAct then
					t.equal(e.PluginAct.plugin, plugin)
					t.equal(e.PluginAct.action.act, "create")
					t.equal(e.PluginAct.action.name, name)
					request = e.PluginAct.request
					creates += 1
				end
			end
			t.equal(creates, 1)
			app:assert_text("Starting it…")
			if first == "catalog" then publish(app) end
			t.equal(type(request), "string")
			app:host_update({ PluginActionFinished = { plugin = plugin, request = request } })
			if first == "reply" then publish(app) end
			app:assert_route('Run(RunId("agent-run"))')
			app:host_update({ PluginActionFinished = { plugin = plugin, request = request } })
			app:assert_route('Run(RunId("agent-run"))')
			app:open("page:heiko-agents/agents")
			click(app, "New agent")
			click(app, prefix .. "name.draft")
			app:type("second-agent")
			click(app, prefix .. "purpose.draft")
			app:type("check releases")
			app:take_events()
			click(app, "Start it")
			local second
			for _, event in ipairs(app:take_events()) do
				if event.PluginAct then
					t.equal(second, nil)
					second = event.PluginAct
				end
			end
			t.equal(second.action.name, "second-agent")
			t.equal(second.request == request, false)
		end)
	end
end

t.screen_property("#165 creation changes only on the matching operation and run", function(draw, app)
	local g = t.gen
	local outcome = draw(g.sampled_from({ "accepted", "cancelled", "rejected" }))
	local explicit = draw(g.booleans())
	local order = draw(g.sampled_from({ "reply before data", "run before catalog", "catalog before run" }))
	if draw(g.booleans()) then app:phone() else app:desktop() end
	app:open("agents")
	click(app, "New agent")
	click(app, prefix .. "name.draft")
	app:type(name)
	click(app, prefix .. "purpose.draft")
	app:type("review changes")
	app:take_events()
	click(app, "Start it")
	local request
	for _, event in ipairs(app:take_events()) do
		if event.PluginAct then
			t.equal(request, nil)
			request = event.PluginAct.request
		end
	end
	t.equal(type(request), "string")
	local function result(id, error)
		app:host_update({ PluginActionFinished = { plugin = plugin, request = id, error = error } })
	end
	local function run()
		app:seed_run({ project = "proj", id = "agent-run", title = "Daily review" })
	end
	result(request .. "-peer")
	app:host_update({ PluginReply = { plugin = plugin, reply = { repo = name } } })
	app:assert_text("Starting it…")
	app:seed_run({ project = "heiko-agent", id = "unrelated-run", title = "Unrelated" })
	app:desktop()
	app:assert_text("Starting it…")

	if outcome == "cancelled" then
		click(app, "Cancel")
		local route = app:route()
		publish(app, explicit)
		result(request)
		app:assert_route(route)
		click(app, "New agent")
		app:assert_hittable("Start it")
		return
	end
	if outcome == "rejected" then
		result(request, "could not make agent")
		app:assert_text("could not make agent")
		click(app, "Start it")
		local retry = app:take_events()[1].PluginAct
		t.equal(retry.action.name, name)
		t.equal(retry.request == request, false)
		result(request)
		app:assert_text("Starting it…")
		request = retry.request
	end

	local keep_draft = draw(g.booleans())
	if keep_draft then
		click(app, prefix .. "purpose.draft")
		app:type(" plus tests")
		app:take_events()
	end
	if order == "reply before data" then
		result(request)
		app:assert_text("Starting it…")
		publish(app, explicit)
	elseif order == "run before catalog" then
		run()
		publish(app, explicit, true)
		app:assert_text("Starting it…")
		result(request)
	else
		publish(app, explicit, true)
		result(request)
		app:assert_text("Starting it…")
		run()
	end
	app:assert_route('Run(RunId("agent-run"))')
	result(request)
	app:assert_route('Run(RunId("agent-run"))')
	app:open("page:heiko-agents/agents")
	click(app, "New agent")
	for _, element in ipairs(app:elements()) do
		if element.id == prefix .. "purpose.draft" then
			t.equal(element.text, if keep_draft then "review changes plus tests" else "")
			return
		end
	end
	error("missing purpose draft")
end, { cases = 16 })
