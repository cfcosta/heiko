local t = require("heiko").test
local ui = require("ui")
local click_search_result = ui.click_search_result
local g = t.gen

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
		t.equal(ui.find_button(app, "✓ reviews"), nil)
	end)
end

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
	app:assert_text("What it should do")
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

local function open_schedule_inspector(app)
	if not ui.find_button(app, "Follow-ups") then
		ui.click_button(app, "Details")
	end
	ui.click_button(app, "Follow-ups")
end

t.screen_property("schedule workflow targets the displayed run with the selected delay", function(draw, app)
	local phone = draw(g.booleans())
	local delay = draw(g.sampled_from({ "In 1 hour", "In 3 hours", "Tomorrow" }))
	local seconds = { ["In 1 hour"] = 3600, ["In 3 hours"] = 10800, Tomorrow = 86400 }
	local note = draw(g.sampled_from({ "review", "check π and 🚀" }))
	if phone then app:phone() else app:desktop() end
	app:open("scheduled-composing")
	open_schedule_inspector(app, phone)
	app:take_events()
	click(app, "plugin-input-heiko-luau-plugins-heiko-schedule/heiko-schedule-note.draft")
	app:type(note)
	click(app, delay)
	local act = actions(app, "heiko-luau-plugins", 1)
	t.equal(act.plugin, "heiko-schedule")
	t.equal(act.action, "create")
	t.equal(act.project, nil, "The host resolves the tracker from the session")
	t.equal(act.run, "scheduled-review")
	t.equal(act.args.seconds, seconds[delay])
	t.equal(act.args.drafts["heiko-schedule-note"], note)
end, { cases = 12 })

-- A plugin draft can survive visually while the Save action reads the
-- original value. Compare the actual payload to the edited field as well.
local function field(app, key)
	for _, el in ipairs(app:elements()) do
		if el.id == key then return el.text end
	end
	error("missing plugin field " .. key)
end

local function editAcrossNavigation(app, phone, step)
	local plugin = "heiko-schedule"
	local input = "heiko-schedule-note"
	local key = "plugin-input-heiko-luau-plugins-" .. plugin .. "/" .. input .. ".draft"
	local run = "scheduled-review"
	local run_title = "Retry jitter fix"
	if phone then app:phone() else app:desktop() end
	app:open("scheduled-composing")
	open_schedule_inspector(app, phone)
	click(app, key)
	app:type("EDIT-MARKER")
	local draft = field(app, key)
	t.equal(draft:find("EDIT-MARKER", 1, true) ~= nil, true)
	if step == "resize" then
		phone = not phone
		if phone then app:phone() else app:desktop() end
	else
		if phone then app:key("escape") end
		if step == "return" then
			ui.click_button(app, "Inbox")
			ui.click_button(app, "Search")
			app:type(run)
			click_search_result(app, run_title)
		else
			ui.click_button(app, "Search")
			app:type("docbert")
			app:key("escape")
		end
	end
	open_schedule_inspector(app, phone)
	t.equal(field(app, key), draft)
	click(app, key)
	app:type("MORE")
	draft = field(app, key)
	t.equal(draft:find("MORE", 1, true) ~= nil, true)
	app:take_events()
	click(app, "In 1 hour")
	local act = actions(app, "heiko-luau-plugins", 1)
	t.equal(act.plugin, plugin)
	t.equal(act.action, "create")
	t.equal(act.run, run)
	t.equal(act.project, nil, "The host resolves the tracker from the session")
	t.equal(act.args.drafts[input], draft)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, step in ipairs({ "resize", "return", "search" }) do
		t.screen(mode .. " schedule draft workflow across " .. step, function(app)
			editAcrossNavigation(app, mode == "phone", step)
		end)
	end
end
