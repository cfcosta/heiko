local t = require("heiko").test
local ui = require("ui")
local click_search_result = ui.click_search_result

local click = ui.click

local function actions(app, plugin, count)
	local found = {}
	for _, event in ipairs(app:take_events()) do
		if not event.Ui then
			t.equal(event.PluginAct.plugin, plugin)
			table.insert(found, event.PluginAct)
		end
	end
	t.equal(#found, count)
	return found[1] and found[1].action, found[1] and found[1].request
end

local function choose_option(app, label)
	if ui.button_id(app, "✓ " .. label) then
		return
	end
	local id = assert(ui.button_id(app, label), "missing " .. label)
	app:scroll_into_view(id)
	ui.click(app, id)
end

local fixtures = require("fixtures")

local function offer_agents(app)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners({ { id = "personal", name = "Personal" } }),
		plugins = { { name = "heiko-agents", description = "Agents", ui = true } },
		plugin_data = {
			["heiko-agents"] = {
				agents = fixtures.empty,
				models = { "model-a", "model-b" },
				default_model = "model-a",
			},
			["heiko-mcp"] = { servers = {
				{ name = "reviews", enabled = true },
				{ name = "disabled", enabled = false },
				{ name = "private", enabled = true },
			} },
		},
	}))
end

local function registration(app)
	app:open("agents")
	offer_agents(app)
	ui.click_button(app, "New agent")
	ui.assert_default_root(app)
	app:take_events()
end

local function finish(app, request, error_message)
	app:host_update({ PluginActionFinished = {
		plugin = "heiko-agents", request = request, error = error_message,
	} })
end

for _, width in { 360, 390, 1440 } do
	t.screen("create an idle agent and retry its own rejected request at " .. width, function(app)
		app:resize(width, if width == 360 then 600 else 940)
		registration(app)
		app:assert_layout_clean()
		click(app, "new-agent-name")
		app:type("test-agent")
		click(app, "new-agent-purpose")
		app:type("review my tests")
		ui.assert_button_absent(app, "reviews")
		choose_option(app, "Model, limits and connections")
		t.equal(ui.find_button(app, "disabled"), nil)
		app:scroll_into_view(assert(ui.button_id(app, "reviews")))
		ui.click_button(app, "reviews")
		choose_option(app, "model-b")
		choose_option(app, "high")
		choose_option(app, "2M")
		choose_option(app, "1 min")
		actions(app, "heiko-agents", 0)

		app:scroll_into_view(assert(ui.button_id(app, "Create agent")))
		ui.click_button(app, "Create agent")
		local act, request = actions(app, "heiko-agents", 1)
		t.equal(act.act, "create")
		t.equal(act.name, "test-agent")
		t.equal(act.purpose, "review my tests")
		t.equal(act.settings.model, "model-b")
		t.equal(act.settings.effort, "high")
		t.equal(act.settings.daily_cap, 2000000)
		t.equal(act.settings.window_secs, 60)
		t.equal(#act.servers, 1)
		t.equal(act.servers[1], "reviews")
		t.equal(type(request), "string")
		app:resize(if width == 390 then 1440 else 390, 940)
		finish(app, "019b3112-4cfa-795e-a754-16ed035fe84d", "Wrong registration")
		app:assert_text("Creating agent…")
		t.equal(ui.find_button(app, "Create agent"), nil)

		finish(app, request, "The name is taken.")
		app:assert_text("The name is taken.")
		ui.click_button(app, "Try again")
		local retry, next_request = actions(app, "heiko-agents", 1)
		t.equal(next_request == request, false)
		t.equal(retry, act)
		finish(app, request, nil)
		app:assert_text("Creating agent…")
		finish(app, next_request, nil)
		ui.click_button(app, "New agent")
		ui.click_button(app, "Create agent")
		actions(app, "heiko-agents", 0)
		choose_option(app, "Model, limits and connections")
		t.equal(ui.find_button(app, "✓ reviews"), nil)
	end)
end

local function new_teammate(app)
	registration(app)
	click(app, "new-agent-name")
	app:type("milo")
	click(app, "new-agent-purpose")
	app:type("Plan the week")
	choose_option(app, "Create agent")
	local act, request = actions(app, "heiko-agents", 1)
	t.equal(act.name, "milo")
	t.equal(act.purpose, "Plan the week")
	-- A delayed receipt for another request cannot claim this draft.
	app:host_update({ PluginReply = {
		plugin = "heiko-agents", request = "019b3112-4cfa-795e-a754-16ed035fe84d",
		reply = { agent = act.name, id = fixtures.actor("alpha") },
	} })
	app:host_update({ PluginReply = {
		plugin = "heiko-agents", request = request,
		reply = { agent = act.name, id = fixtures.actor("beta") },
	} })
	-- A replay cannot swap the agent after the first valid receipt.
	app:host_update({ PluginReply = {
		plugin = "heiko-agents", request = request,
		reply = { agent = act.name, id = fixtures.actor("alpha") },
	} })
	return request
end

local function team_catalog(app)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners({ { id = fixtures.scope("beta"), name = "milo" } }),
		plugins = { { name = "heiko-agents", description = "Agents", ui = true } },
		plugin_data = { ["heiko-agents"] = { agents = { {
			id = fixtures.actor("beta"), name = "milo", purpose = "Plan the week",
			status = { state = "waiting" }, triggers = fixtures.empty,
			used_today = 0, grant = { since = 86400, tokens = 0 }, queued = 0,
		} } } },
	}))
end

for _, mode in { "desktop", "phone" } do
	t.screen("client_agent_first_request " .. mode .. " opens the new workspace and waits for Send", function(app)
		app[mode](app)
		local request = new_teammate(app)
		if mode == "phone" then team_catalog(app) end
		finish(app, request)
		if mode == "desktop" then team_catalog(app) end
		t.equal(app:active_owner(), fixtures.scope("beta"))
		t.equal(app:route():find("Inbox", 1, true), 1)
		ui.assert_default_root(app)
		app:assert_text("Plan the week")
		app:assert_layout_clean()
		ui.click_button(app, "Build an app")
		assert(ui.find_by_id(app, "team-message").text:find("app", 1, true))
		ui.click_button(app, "Set a routine")
		assert(ui.find_by_id(app, "team-message").text:find("Every Monday", 1, true))
		click(app, "team-message")
		app:key("ctrl+a")
		app:type("Help me plan tomorrow")
		t.equal(ui.find_by_id(app, "team-message").text, "Help me plan tomorrow")
		ui.click_button(app, "View issues")
		t.equal(app:route():find("Issues", 1, true), 1)
		ui.click_button(app, "Inbox")
		actions(app, "heiko-agents", 0)
		ui.click_button(app, "Send")
		local act = actions(app, "heiko-agents", 1)
		t.equal(act, { act = "for", agent = fixtures.actor("beta"), operation = { say = "Help me plan tomorrow" } })
	end)
end

t.screen("client_agent_first_request ignores late roster updates after leaving", function(app)
	app:desktop()
	local request = new_teammate(app)
	finish(app, request)
	ui.click_button(app, "Inbox")
	team_catalog(app)
	t.equal(app:active_owner(), "personal")
	ui.assert_button_absent(app, "Build an app")
end)

t.screen("client_agent_first_request small phone keeps the agent’s settings in reach", function(app)
	app:resize(360, 600)
	local request = new_teammate(app)
	finish(app, request)
	team_catalog(app)
	app:assert_layout_clean()
	app:assert_hittable("team-message")
	ui.assert_button_hittable(app, "Send")
	choose_option(app, "Agent settings")
	ui.assert_default_root(app)
	app:assert_text("Effort")
	assert(app:route():find(fixtures.actor("beta"), 1, true))
	actions(app, "heiko-agents", 0)
end)

t.screen("the agent command only prefills the local form", function(app)
	app:desktop()
	app:open("new-run")
	offer_agents(app)
	app:click("composer-input")
	app:type("/ag")
	app:assert_hittable("slash-agent")
	app:type("ent triage my reviews")
	app:take_events()
	app:key("enter")
	ui.assert_default_root(app)
	app:assert_text("Role")
	actions(app, "heiko-agents", 0)
	ui.click_button(app, "Create agent")
	local act, request = actions(app, "heiko-agents", 1)
	t.equal(act.name, "triage-reviews")
	t.equal(act.purpose, "triage my reviews")
	t.equal(#act.servers, 0)
	ui.click_button(app, "Inbox")
	local away = app:route()
	t.equal(away:find("Inbox", 1, true), 1)
	finish(app, request, nil)
	t.equal(app:route(), away)
	actions(app, "heiko-agents", 0)
end)

t.screen("clicking the agent suggestion opens the same form without a run", function(app)
	app:open("new-run")
	offer_agents(app)
	app:click("composer-input")
	app:type("/ag")
	app:take_events()
	click(app, "slash-agent")
	app:assert_hittable("new-agent-purpose")
	actions(app, "heiko-agents", 0)
end)
