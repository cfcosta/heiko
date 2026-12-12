-- Inbox triage, routes, and plugin actions.
local heiko = require("heiko")
local t = heiko.test

t.screen("inbox tabs, Open the run, and New run button all work", function(app)
	app:desktop()
	app:open("inbox")
	app:assert_visible("inbox-tab-waiting")
	app:assert_visible("inbox-tab-done")

	app:click("inbox-tab-done")
	t.equal(app:route(), "Inbox { done: true, item: None }", "Done tab switches inbox route to done=true")
	app:assert_layout_clean()

	app:click("inbox-tab-waiting")
	t.equal(app:route(), "Inbox { done: false, item: None }", "Waiting tab switches inbox route back to done=false")

	app:click("inbox-open-run")
	t.equal(string.sub(app:route(), 1, 4), "Run(", "Open the run navigates to the previewed run")
	app:assert_layout_clean()

	app:open("inbox")
	app:click("inbox-new-run")
	t.equal(app:route(), "NewRun", "Inbox New run button opens NewRun")
end)

t.screen("inbox triage covers waiting variants, done tab, and opening runs", function(app)
	app:desktop()
	local inbox_screens = {
		"inbox",
		"inbox-ask",
		"inbox-stopped",
		"inbox-land",
		"inbox-move",
		"inbox-pr",
		"inbox-issues",
		"inbox-rule",
		"inbox-server",
		"inbox-done",
	}
	for _, name in ipairs(inbox_screens) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- Switch between Waiting and Done tabs interactively.
	app:open("inbox")
	app:click("inbox-tab-done")
	app:assert_route("Inbox { done: true, item: None }")
	app:assert_layout_clean()

	app:click("inbox-tab-waiting")
	app:assert_route("Inbox { done: false, item: None }")
	app:assert_layout_clean()

	-- Narrow desktop width (720x600) keeps Inbox preview header inside bounds.
	app:resize(720, 600)
	app:open("inbox")
	app:assert_visible("inbox-open-run")
	app:assert_layout_clean()

	-- Open a run from Inbox, then return via New run.
	app:desktop()
	app:open("inbox-ask")
	app:assert_visible("inbox-open-run")
	app:click("inbox-open-run")
	app:assert_layout_clean()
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

-- Pin: the layout sweep found the Done tab overflowing a 720-wide desktop.
t.screen("done inbox stays inside a 720-wide desktop", function(app)
	app:resize(720, 600)
	app:open("inbox-done")
	app:assert_layout_clean()
end)
