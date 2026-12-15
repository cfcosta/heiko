-- Inbox triage, routes, and plugin actions.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click = ui.click

local function find_inbox_tab(app, prefix)
	return ui.find_element(app, function(el)
		return el.kind == "button" and string.sub(el.text, 1, #prefix) == prefix
	end)
end

t.screen("inbox tabs, Open the run, and New run button all work", function(app)
	app:desktop()
	app:open("inbox")
	local waiting_tab = assert(find_inbox_tab(app, "Waiting"), "missing Waiting tab")
	local done_tab = assert(find_inbox_tab(app, "Done"), "missing Done tab")
	app:assert_visible(waiting_tab.id)
	app:assert_visible(done_tab.id)

	click(app, done_tab.id)
	t.equal(app:route(), "Inbox { done: true, item: None }", "Done tab switches inbox route to done=true")
	app:assert_layout_clean()

	waiting_tab = assert(find_inbox_tab(app, "Waiting"), "missing Waiting tab")
	click(app, waiting_tab.id)
	t.equal(app:route(), "Inbox { done: false, item: None }", "Waiting tab switches inbox route back to done=false")

	ui.click_button(app, "Open the run")
	t.equal(string.sub(app:route(), 1, 4), "Run(", "Open the run navigates to the previewed run")
	app:assert_layout_clean()

	app:open("inbox")
	ui.click_button(app, "New run", 244)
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
	click(app, assert(find_inbox_tab(app, "Done"), "missing Done tab").id)
	app:assert_route("Inbox { done: true, item: None }")
	app:assert_layout_clean()

	click(app, assert(find_inbox_tab(app, "Waiting"), "missing Waiting tab").id)
	app:assert_route("Inbox { done: false, item: None }")
	app:assert_layout_clean()

	-- Narrow desktop width (720x600) keeps Inbox preview header inside bounds.
	app:resize(720, 600)
	app:open("inbox")
	app:assert_visible(assert(ui.button_id(app, "Open the run"), "missing Open the run button"))
	app:assert_layout_clean()

	-- Open a run from Inbox, then return via New run.
	app:desktop()
	app:open("inbox-ask")
	app:assert_visible(assert(ui.button_id(app, "Open the run"), "missing Open the run button"))
	ui.click_button(app, "Open the run")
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
		app:assert_hittable("Waiting")
		app:assert_text("2")
		app:assert_hittable("Done")
		if width < 720 then
			ui.assert_not_hittable(app, "Open the run")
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
		app:assert_hittable("Waiting")
		app:assert_text("3")
		if width >= 720 then
			app:assert_route('Inbox { done: false, item: Some("inbox-waiting-a") }')
			app:assert_text("alpha preview details")
			ui.assert_not_text(app, "earlier offscreen preview payload")
		end
		t.equal(#app:take_events(), 0)
		click(app, "Done")
		app:assert_route("Inbox { done: true, item: None }")
		click_row(app, "Resolved in triage", width >= 720)
		if width < 720 then
			app:assert_route('Run(RunId("inbox-finished"))')
			click(app, "Back")
			app:assert_route("Inbox { done: true, item: None }")
		else
			app:assert_route('Inbox { done: true, item: Some("inbox-done-inbox-finished") }')
		end
		click(app, "Waiting")
		app:assert_route("Inbox { done: false, item: None }")
		app:assert_layout_clean()
	end)
end

t.screen("client_inbox_list distinguishes missing data and keeps a removed selection inert", function(app)
	app:desktop()
	app:open("client-inbox-unloaded")
	inbox_catalog(app)
	app:assert_text("Loading Inbox…")
	ui.assert_not_text(app, "All caught up.")
	app:host_update({History = json.decode("[]")})
	app:assert_text("All caught up.")
	seed(app, "waiting-a", "Waiting alpha", "waiting", "alpha preview details")
	seed(app, "waiting-b", "Waiting beta", "waiting", "beta preview details")
	click_row(app, "Waiting alpha", true)
	app:take_events()
	inbox_catalog(app, {"waiting-a"})
	app:assert_route('Inbox { done: false, item: Some("inbox-waiting-a") }')
	app:assert_text("Select an item to preview.")
	ui.assert_not_hittable(app, "Open the run")
	ui.assert_not_text(app, "beta preview details")
	t.equal(#app:take_events(), 0)
end)

t.screen("client_inbox_list mounts the native plugin row without answering on redraw", function(app)
	app:desktop()
	app:open("client-inbox")
	if app:root().platform == "phone" then
		app:phone()
		ui.assert_not_hittable(app, "Open the run")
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
	local sent = ui.events(app, "PluginAct")
	t.equal(#sent, 1)
	t.equal(sent[1].plugin == "heiko-luau-plugins" or sent[1].plugin == "heiko-mcp", true, "plugin inbox action emits PluginAct")
end)

t.screen("client_inbox_list keeps offscreen preview bodies out of the list", function(app)
	app:resize(1440, 600)
	inbox_catalog(app)
	app:open("client-repositories")
	for i = 1, 20 do
		seed(app, "long-list-" .. i, "Long inbox item " .. i, "waiting", "preview payload [" .. i .. "]")
	end
	app:open("client-inbox")
	app:assert_hittable("Waiting")
	app:assert_text("20")
	app:assert_text("preview payload [20]")
	t.equal(inbox_row(app, "Long inbox item 1", true), nil)
	ui.assert_not_text(app, "preview payload [1]")
	t.equal(#app:take_events(), 0)
end)

local function say_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			table.insert(out, ev.Say)
		end
	end
	return out
end

local function has_new_run(events)
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			return true
		end
	end
	return false
end

local function plugin_act_events(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil then
			table.insert(out, ev.PluginAct)
		end
	end
	return out
end

t.screen("client_inbox_preview isolates drafts across A/B/C, replies only to B, and opens B", function(app)
	app:desktop()
	inbox_catalog(app)
	app:host_update({History = json.decode("[]")})
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	seed(app, "run-a", "Run A active", "waiting", "run A question")
	seed(app, "run-b", "Run B target", "waiting", "run B question")
	seed(app, "run-c", "Run C other", "waiting", "run C question")

	-- Open run A first so last_open_run is A, distinct from previewed B.
	click_row(app, "Run A active", true)
	click(app, "Open the run")
	app:assert_route('Run(RunId("run-a"))')

	-- Return to Inbox, preview B, and type B's draft.
	app:open("client-inbox")
	click_row(app, "Run B target", true)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-b") }')
	app:assert_text("run B question")
	app:click("composer-input")
	app:type("reply for B")

	-- Switch to C: independent draft, type C's draft.
	click_row(app, "Run C other", true)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-c") }')
	app:assert_text("run C question")
	app:click("composer-input")
	app:type("draft for C")

	-- Return to B and send via Send button: only B receives Say, never A or NewRun.
	click_row(app, "Run B target", true)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-b") }')
	app:take_events()
	click(app, "Send")
	local sent = app:take_events()
	local says = say_events(sent)
	t.equal(#says, 1, "only one Say event emitted")
	t.equal(says[1].run, "run-b", "only previewed run B receives the reply")
	t.equal(says[1].text, "reply for B", "B receives its own draft text")
	t.equal(has_new_run(sent), false, "Inbox preview send never emits NewRun")

	-- Redraws after send must not repeat a send.
	app:resize(720, 900)
	app:resize(1440, 900)
	t.equal(#say_events(app:take_events()), 0, "redraws must not repeat a send")

	-- C's draft is preserved independently.
	click_row(app, "Run C other", true)
	app:assert_route('Inbox { done: false, item: Some("inbox-run-c") }')
	app:take_events()
	click(app, "Send")
	local c_says = say_events(app:take_events())
	t.equal(#c_says, 1, "C still has its independent draft ready to send")
	t.equal(c_says[1].run, "run-c")
	t.equal(c_says[1].text, "draft for C")

	-- Open the run from B selects B (not A).
	click_row(app, "Run B target", true)
	click(app, "Open the run")
	app:assert_route('Run(RunId("run-b"))')
	app:assert_layout_clean()
end)

t.screen("client_inbox_preview guards removed items, disabled Enter, and preserves C draft", function(app)
	app:desktop()
	inbox_catalog(app)
	app:host_update({History = json.decode("[]")})
	app:open("client-inbox")
	t.equal(app:root().owner.package, "heiko-default-root")

	seed(app, "run-a", "Run A active", "waiting", "run A question")
	seed(app, "run-b", "Run B target", "waiting", "run B question")
	seed(app, "run-c", "Run C other", "waiting", "run C question")

	-- Open run A so last_open_run is A.
	click_row(app, "Run A active", true)
	click(app, "Open the run")
	app:assert_route('Run(RunId("run-a"))')

	app:open("client-inbox")
	-- Empty/disabled answer cannot fire through Enter.
	click_row(app, "Run B target", true)
	app:click("composer-input")
	app:take_events()
	app:key("enter")
	local empty_enter = app:take_events()
	t.equal(#say_events(empty_enter), 0, "disabled Send cannot fire through Enter")
	t.equal(has_new_run(empty_enter), false, "disabled Send Enter never emits NewRun")

	-- Save draft for C, then start typing in B and remove B mid-typing.
	click_row(app, "Run C other", true)
	app:click("composer-input")
	app:type("preserve C")

	click_row(app, "Run B target", true)
	app:click("composer-input")
	app:type("unsent B")
	app:take_events()

	inbox_catalog(app, {"run-b"})
	app:assert_text("Select an item to preview.")
	ui.assert_not_hittable(app, "Send")
	app:key("enter")
	local after_remove = app:take_events()
	t.equal(#say_events(after_remove), 0, "removed B cannot emit Say to A or C")
	t.equal(has_new_run(after_remove), false, "removed B cannot emit NewRun")

	-- Switching to C confirms C's draft is untouched.
	click_row(app, "Run C other", true)
	app:take_events()
	click(app, "Send")
	local c_says = say_events(app:take_events())
	t.equal(#c_says, 1)
	t.equal(c_says[1].run, "run-c")
	t.equal(c_says[1].text, "preserve C")
end)

t.screen("client_inbox_preview dispatches plugin preview actions without redraw repeats", function(app)
	app:desktop()
	app:open("client-inbox")
	if app:root().platform == "phone" then
		return
	end
	app:open("inbox-rule")
	t.equal(app:root().owner.package, "heiko-default-root")
	local preview_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 21) == "inbox-plugin-preview-" then
			preview_btn = el
			break
		end
	end
	assert(preview_btn, "plugin row exposes a preview button")
	click(app, preview_btn.id)
	app:take_events()
	app:resize(720, 900)
	app:resize(1440, 900)
	t.equal(#plugin_act_events(app:take_events()), 0, "redraws must not fire plugin actions")

	local row_act = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 17) == "inbox-plugin-act-" then
			row_act = el
			break
		end
	end
	assert(row_act, "plugin row exposes an action label")

	local answer_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 7) == "client-" and el.text == row_act.text and el.x >= 560 then
			answer_btn = el
			break
		end
	end
	assert(answer_btn, "Luau Inbox preview renders plugin answer button")
	click(app, answer_btn.id)
	local acts = plugin_act_events(app:take_events())
	t.equal(#acts, 1, "clicking plugin preview answer emits one PluginAct")
	t.equal(acts[1].plugin == "heiko-luau-plugins" or acts[1].plugin == "heiko-mcp", true, "plugin preview action emits PluginAct")
	app:assert_layout_clean()
end)

for _, width in ipairs({390, 719}) do
	t.screen("client_inbox_preview supports single-column phone detail and Back at " .. width .. " px", function(app)
		app:resize(width, 900)
		inbox_catalog(app)
		app:host_update({History = json.decode("[]")})
		app:open("client-inbox")
		t.equal(app:root().owner.package, "heiko-default-root")
		seed(app, "phone-done", "Phone resolved", "done")
		seed(app, "phone-b", "Phone waiting B", "waiting", "phone B preview payload")

		click(app, "Preview")
		app:assert_route('Inbox { done: false, item: Some("inbox-phone-b") }')
		app:assert_text("phone B preview payload")
		app:assert_hittable("Back")
		app:assert_hittable("Open the run")

		app:click("composer-input")
		app:type("phone reply B")
		app:take_events()
		click(app, "Send")
		local says = say_events(app:take_events())
		t.equal(#says, 1)
		t.equal(says[1].run, "phone-b")
		t.equal(says[1].text, "phone reply B")

		click(app, "Back")
		app:assert_route("Inbox { done: false, item: None }")

		-- Verify Done tab single-column preview Back preserves done=true.
		click(app, "Done")
		app:assert_route("Inbox { done: true, item: None }")
		click(app, "Preview")
		app:assert_route('Inbox { done: true, item: Some("inbox-done-phone-done") }')
		click(app, "Back")
		app:assert_route("Inbox { done: true, item: None }")
		app:assert_layout_clean()
	end)
end
