local t = require("heiko").test
local ui = require("ui")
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

t.screen_property("agent workflow keeps configuration across create rejection and retry", function(draw, app)
	local phone = draw(g.booleans())
	local model = draw(g.sampled_from({ "gpt-6.2-sol", "gpt-6.1-mini", "gpt-5.4", "gpt-5.4-mini" }))
	local caps = { ["250k"] = 250000, ["500k"] = 500000, ["1M"] = 1000000, ["2M"] = 2000000, ["5M"] = 5000000 }
	local windows = { ["10 s"] = 10, ["30 s"] = 30, ["1 min"] = 60, ["5 min"] = 300 }
	local cap = draw(g.sampled_from({ "250k", "500k", "1M", "2M", "5M" }))
	local window = draw(g.sampled_from({ "10 s", "30 s", "1 min", "5 min" }))
	if phone then app:phone() else app:desktop() end
	app:open("agents")
	click(app, "New agent")
	app:take_events()
	click(app, "Start it")
	actions(app, "heiko-agents", 0)
	local prefix = "plugin-input-heiko-agents-new-agent-"
	click(app, prefix .. "name.draft")
	app:type("test-agent")
	click(app, prefix .. "purpose.draft")
	app:type("review my tests")
	click(app, model)
	click(app, cap)
	click(app, window)
	for attempt = 1, 2 do
		click(app, "Start it")
		local act, request = actions(app, "heiko-agents", 1)
		t.equal(act.act, "create")
		t.equal(act.name, "test-agent")
		t.equal(act.purpose, "review my tests")
		t.equal(act.model, model)
		t.equal(act.daily_cap, caps[cap])
		t.equal(act.window_secs, windows[window])
		if attempt == 1 then
			if phone then app:desktop() else app:phone() end
			app:assert_text("Starting it…")
			app:click("Starting it…")
			actions(app, "heiko-agents", 0)
			app:host_update({ PluginActionFinished = { plugin = "heiko-agents", request = request, error = "offline" } })
			app:assert_text("offline")
		end
	end
end, { cases = 12 })

local function open_schedule_inspector(app)
	if not ui.find_button(app, "Luau-plugins") then
		ui.click_button(app, "Details")
	end
	ui.click_button(app, "Luau-plugins")
end

local function click_search_result(app, label)
	local in_search = false
	for _, el in ipairs(app:elements()) do
		if el.id == "search-palette-dialog" then
			in_search = true
		elseif in_search and el.kind == "button" and el.text == label then
			app:assert_hittable(el.id)
			app:click(el.id)
			return
		end
	end
	error("missing search result " .. label)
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
	t.equal(act.project, "heiko-agent")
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

local function editAcrossNavigation(app, phone, plan, step)
	local plugin = plan and "heiko-plan" or "heiko-schedule"
	local input = plan and "heiko-plan-editor" or "heiko-schedule-note"
	local key = "plugin-input-heiko-luau-plugins-" .. plugin .. "/" .. input .. ".draft"
	local run = plan and "retry-after" or "scheduled-review"
	local run_title = plan and "retry-after" or "Retry jitter fix"
	if phone then app:phone() else app:desktop() end
	app:open(plan and "plan-first-editing" or "scheduled-composing")
	if not plan then open_schedule_inspector(app, phone) end
	click(app, key)
	app:type("EDIT-MARKER")
	local draft = field(app, key)
	t.equal(draft:find("EDIT-MARKER", 1, true) ~= nil, true)
	if step == "resize" then
		phone = not phone
		if phone then app:phone() else app:desktop() end
	else
		if phone and not plan then app:key("escape") end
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
	if not plan then open_schedule_inspector(app, phone) end
	t.equal(field(app, key), draft)
	click(app, key)
	app:type("MORE")
	draft = field(app, key)
	t.equal(draft:find("MORE", 1, true) ~= nil, true)
	app:take_events()
	click(app, plan and "Save as a new version" or "In 1 hour")
	local act = actions(app, "heiko-luau-plugins", 1)
	t.equal(act.plugin, plugin)
	t.equal(act.action, plan and "save" or "create")
	t.equal(act.run, run)
	t.equal(act.project, "heiko-agent")
	t.equal(act.args.drafts[input], draft)
end

for _, mode in ipairs({ "desktop", "phone" }) do
	for _, form in ipairs({ "plan", "schedule" }) do
		for _, step in ipairs({ "resize", "return", "search" }) do
			t.screen(mode .. " " .. form .. " draft workflow across " .. step, function(app)
				editAcrossNavigation(app, mode == "phone", form == "plan", step)
			end)
		end
	end
end
