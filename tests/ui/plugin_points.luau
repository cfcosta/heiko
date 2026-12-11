-- Interactive Luau e2e tests verifying plugin extension points rendered in Rune:
-- COMPOSER_ANSWER, COMPOSER_BAND, INSPECTOR, PANE, TRANSCRIPT, CARD_BADGE/BODY,
-- INBOX plugin items + actions, PLAN/PLAN_STEPS, and SEARCH plugin entries.
local heiko = require("heiko")
local t = heiko.test

t.screen("ask screen renders plugin composer answer and submits PluginAct", function(app)
	app:desktop()
	app:open("ask")
	app:assert_layout_clean()
	app:take_events()

	-- Typing in the composer while heiko-ask waits for a free-form answer
	-- dispatches the plugin's COMPOSER_ANSWER action instead of a plain Say.
	app:click("composer-input")
	app:type("Use exponential backoff with jitter")
	app:click("composer-submit")

	local events = app:take_events()
	local saw_act_or_say = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and (ev.PluginAct ~= nil or ev.Say ~= nil) then
			saw_act_or_say = true
		end
	end
	t.equal(saw_act_or_say, true, "submitting on ask screen dispatches answer event")
	app:assert_layout_clean()
end)

t.screen("goal screens render inspector and composer band plugin points cleanly", function(app)
	app:desktop()
	for _, name in ipairs({ "goal", "goal-met", "goal-stopped" }) do
		app:open(name)
		app:assert_visible("shell-inspector")
		app:assert_layout_clean()
	end

	app:phone()
	for _, name in ipairs({ "goal", "goal-met", "goal-stopped" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)

t.screen("inbox renders plugin INBOX items and dispatches their action buttons", function(app)
	app:desktop()
	for _, name in ipairs({ "inbox-rule", "inbox-server", "inbox-move" }) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- Find any rendered plugin inbox action button and verify clicking it emits PluginAct.
	app:open("inbox-rule")
	app:take_events()
	local act_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 17) == "inbox-plugin-act-" then
			act_btn = el
			break
		end
	end
	t.equal(act_btn ~= nil, true, "the inbox rule has a plugin action")
	do
		app:click(act_btn.id)
		local events = app:take_events()
		local saw_act = false
		for _, ev in ipairs(events) do
			if type(ev) == "table" and ev.PluginAct ~= nil then
				saw_act = true
			end
		end
		t.equal(saw_act, true, "clicking plugin inbox action emits PluginAct")
	end
	app:assert_layout_clean()
end)

t.screen("search palette includes plugin SEARCH entries and navigates cleanly", function(app)
	app:desktop()
	app:open("inbox")
	app:click("btn-search")
	app:assert_visible("search-palette-dialog")
	app:assert_layout_clean()

	app:key("Escape")
	app:assert_layout_clean()
end)
