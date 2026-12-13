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

local function inbox_catalog(app, closed)
	app:seed_catalog({
		projects = {{id = "triage", name = "Triage"}},
		closed_runs = closed,
	})
end

local function seed(app, id, title, status, prompt)
	app:seed_run({id = id, title = title, project = "triage", inbox_status = status, prompt = prompt})
end

local function click(app, label)
	app:assert_hittable(label)
	app:click(label)
end

local function inbox_row(app, label, desktop)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label and (not desktop or el.x >= 244) then
			if pcall(function() app:assert_hittable(el.id) end) then return el.id end
		end
	end
	return nil
end

local function click_row(app, label, desktop)
	app:click(assert(inbox_row(app, label, desktop), "missing Inbox row " .. label))
end

for _, width in ipairs({390, 719, 720, 1440}) do
	t.screen("client_inbox_list keeps item identity and tabs at " .. width .. " px", function(app)
		app:resize(width, 900)
		inbox_catalog(app)
		app:host_update({History = json.decode("[]")})
		app:open("client-inbox")
		t.equal(app:root().owner.package, "heiko-default-root")
		seed(app, "inbox-finished", "Resolved in triage", "done")
		seed(app, "waiting-a", "Waiting alpha", "waiting", "alpha preview details")
		seed(app, "waiting-b", "Waiting beta", "waiting", "beta preview details")
		app:assert_hittable("Waiting (2)")
		app:assert_hittable("Done (1)")
		if width < 720 then
			t.equal(pcall(function() app:assert_hittable("Open the run") end), false)
			click_row(app, "Waiting alpha", width >= 720)
			app:assert_route('Run(RunId("waiting-a"))')
			click(app, "Back")
			app:assert_route("Inbox { done: false, item: None }")
		else
			app:assert_hittable("Open the run")
			click_row(app, "Waiting alpha", width >= 720)
			app:assert_route('Inbox { done: false, item: Some("inbox-waiting-a") }')
		end

		app:take_events()
		seed(app, "waiting-c", "Waiting newer", "waiting", "earlier offscreen preview payload")
		app:assert_hittable("Waiting (3)")
		if width >= 720 then
			app:assert_route('Inbox { done: false, item: Some("inbox-waiting-a") }')
			app:assert_text("alpha preview details")
			t.equal(pcall(function() app:assert_text("earlier offscreen preview payload") end), false)
		end
		t.equal(#app:take_events(), 0)
		click(app, "Done (1)")
		app:assert_route("Inbox { done: true, item: None }")
		click_row(app, "Resolved in triage", width >= 720)
		if width < 720 then
			app:assert_route('Run(RunId("inbox-finished"))')
			click(app, "Back")
			app:assert_route("Inbox { done: true, item: None }")
		else
			app:assert_route('Inbox { done: true, item: Some("inbox-done-inbox-finished") }')
		end
		click(app, "Waiting (3)")
		app:assert_route("Inbox { done: false, item: None }")
		app:assert_layout_clean()
	end)
end

t.screen("client_inbox_list distinguishes missing data and keeps a removed selection inert", function(app)
	app:desktop()
	app:open("client-inbox-unloaded")
	inbox_catalog(app)
	app:assert_text("Loading Inbox…")
	t.equal(pcall(function() app:assert_text("All caught up.") end), false)
	app:host_update({History = json.decode("[]")})
	app:assert_text("All caught up.")
	seed(app, "waiting-a", "Waiting alpha", "waiting", "alpha preview details")
	seed(app, "waiting-b", "Waiting beta", "waiting", "beta preview details")
	click_row(app, "Waiting alpha", true)
	app:take_events()
	inbox_catalog(app, {"waiting-a"})
	app:assert_route('Inbox { done: false, item: Some("inbox-waiting-a") }')
	app:assert_text("Select an item to preview.")
	t.equal(pcall(function() app:assert_hittable("Open the run") end), false)
	t.equal(pcall(function() app:assert_text("beta preview details") end), false)
	t.equal(#app:take_events(), 0)
end)

t.screen("client_inbox_list mounts the native plugin row without answering on redraw", function(app)
	app:desktop()
	app:open("client-inbox")
	if app:root().platform == "phone" then
		app:phone()
		t.equal(pcall(function() app:assert_hittable("Open the run") end), false)
		return
	end
	app:open("inbox-rule")
	t.equal(app:root().owner.package, "heiko-default-root")
	app:take_events()
	local selected = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 17) == "inbox-plugin-act-" then
			selected = el
			break
		end
	end
	assert(selected, "the mounted inbox rule provides its real action")
	app:resize(720, 900)
	app:resize(1440, 900)
	for _, event in ipairs(app:take_events()) do t.equal(event.PluginAct, nil) end
	click(app, selected.id)
	local sent = {}
	for _, event in ipairs(app:take_events()) do
		if event.PluginAct then table.insert(sent, event.PluginAct) end
	end
	t.equal(#sent, 1)
	t.equal(sent[1].plugin, "heiko-luau-plugins")
end)

t.screen("client_inbox_list keeps offscreen preview bodies out of the list", function(app)
	app:resize(1440, 600)
	inbox_catalog(app)
	app:open("client-repositories")
	for i = 1, 20 do
		seed(app, "long-list-" .. i, "Long inbox item " .. i, "waiting", "preview payload [" .. i .. "]")
	end
	app:open("client-inbox")
	app:assert_hittable("Waiting (20)")
	app:assert_text("preview payload [20]")
	t.equal(inbox_row(app, "Long inbox item 1", true), nil)
	t.equal(pcall(function() app:assert_text("preview payload [1]") end), false)
	t.equal(#app:take_events(), 0)
end)
