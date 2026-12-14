-- Run transcript, streaming, steering, forks, and the run inspector.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local function has_text_substr(app, needle, min_x, max_x)
	for _, el in ipairs(app:elements()) do
		if
			el.text ~= nil
			and string.find(el.text, needle, 1, true) ~= nil
			and (min_x == nil or el.x >= min_x)
			and (max_x == nil or el.x <= max_x)
		then
			return true
		end
	end
	return false
end

local function find_button_prefix(app, prefix, min_x)
	return ui.find_element(app, function(el)
		return el.kind == "button"
			and el.text ~= nil
			and string.sub(el.text, 1, #prefix) == prefix
			and (min_x == nil or el.x >= min_x)
	end)
end

local function inspector_text_count(app)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.kind == "text" and el.x >= 244 and el.x <= 540 then
			count = count + 1
		end
	end
	return count
end

t.screen("steering and canceling an active run emits Say and Cancel events", function(app)
	app:desktop()
	app:open("run")
	app:assert_visible("composer-input")
	local stop_btn = assert(ui.find_button(app, "Cancel run", 244), "missing Cancel run button")
	app:assert_visible(stop_btn.id)

	app:click("composer-input")
	app:type("Also add a unit test")
	app:take_events()
	app:click("composer-submit")
	local events = app:take_events()
	local said = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Say ~= nil then
			said = ev.Say
		end
	end
	t.equal(said ~= nil, true, "submitting on Run emits WorkspaceEvent::Say")
	t.equal(said.text, "Also add a unit test", "Say carries the typed steering text")

	app:take_events()
	ui.click_button(app, "Cancel run", 244)
	local cancel_events = app:take_events()
	local canceled = false
	for _, ev in ipairs(cancel_events) do
		if type(ev) == "table" and ev.Cancel ~= nil then
			canceled = true
		end
	end
	t.equal(canceled, true, "clicking Cancel the run emits WorkspaceEvent::Cancel")
end)

t.screen("live HostUpdate Titled updates the open run header immediately", function(app)
	app:desktop()
	app:open("run")
	app:host_update({
		Titled = {
			run = "retry-after",
			title = "Honor Retry-After header cleanly",
		},
	})
	app:assert_text("Honor Retry-After header cleanly")
	app:assert_layout_clean()
end)

t.screen("Fork button on active run emits WorkspaceEvent::Fork", function(app)
	app:desktop()
	app:open("run")
	app:run_event({
		TurnEnd = {
			run = "retry-after",
			turn = 1,
			usage = {
				input = 0,
				output = 0,
				cacheRead = 0,
				cacheWrite = 0,
				totalTokens = 0,
				cost = {
					input = 0,
					output = 0,
					cacheRead = 0,
					cacheWrite = 0,
					total = 0,
				},
			},
		},
	})
	app:take_events()

	app:click("composer-input")
	app:type("Try alternative lock-free design")
	local fork_btn = assert(
		ui.find_element(app, function(el)
			return el.kind == "button"
				and el.text ~= nil
				and (el.text == "Fork" or string.sub(el.text, 1, 15) == "Fork from turn ")
		end),
		"missing Fork button"
	)
	app:assert_visible(fork_btn.id)
	ui.click(app, fork_btn.id)

	local events = app:take_events()
	local fork_prompt = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.Fork ~= nil then
			fork_prompt = ev.Fork.prompt
		end
	end
	t.equal(fork_prompt, "Try alternative lock-free design", "Fork emits WorkspaceEvent::Fork with composer prompt")
	app:assert_layout_clean()
end)

t.screen("Inspector Events toggle expands and collapses cleanly", function(app)
	app:desktop()
	app:open("run")
	local toggle = assert(find_button_prefix(app, "Events (", 244), "missing Events toggle")
	app:assert_visible(toggle.id)
	local collapsed_count = inspector_text_count(app)

	-- Open Events drawer and verify events list renders cleanly.
	ui.click(app, toggle.id)
	t.equal(inspector_text_count(app) > collapsed_count, true, "expanding Events renders event rows")
	app:assert_layout_clean()

	-- Collapse Events drawer back closed and verify it is gone.
	toggle = assert(find_button_prefix(app, "Events (", 244), "missing Events toggle")
	ui.click(app, toggle.id)
	t.equal(inspector_text_count(app), collapsed_count, "second click collapses events list")
	app:assert_layout_clean()
end)

t.screen("run transcript renders markdown headings, bold, code, lists, and tables instead of raw syntax", function(app)
	app:fresh()
	app:seed_catalog({
		signed_in = true,
		chatgpt_connected = true,
		pull_requests = true,
		default_model = "gpt-6.2-sol",
		models = {
			{ id = "gpt-6.2-sol", name = "GPT-6.2 Sol", provider = "ChatGPT", context = 272000 },
		},
		projects = {
			{
				id = "p-1",
				name = "Demo Project",
				repositories = {
					{ id = "repo-1", name = "demo-repo", trunk = "main" },
				},
			},
		},
	})
	app:seed_run({
		id = "run-md",
		project = "p-1",
		title = "Audit valuations",
		model = "gpt-6.2-sol",
		phase = "Done",
	})
	app:run_event({
		TextDelta = {
			run = "run-md",
			delta = "## ISSUES: valuations\n\nI audited `core.listing_model` with **zero mismatches**.\n\n1. **First item** in list\n\n| View | Evidence |\n|---|---|\n| `listing_model` | 757 rows |",
		},
	})
	app:desktop()
	app:open("inbox")
	ui.click_button(app, "Audit valuations")
	app:assert_layout_clean()

	app:assert_text("ISSUES: valuations")
	app:assert_text("core.listing_model")
	app:assert_text("zero mismatches")
	app:assert_text("Evidence")
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil then
			if string.find(el.text, "## ISSUES", 1, true) ~= nil then
				error("raw markdown heading rendered: " .. el.text)
			end
			if string.find(el.text, "**zero mismatches**", 1, true) ~= nil then
				error("raw markdown bold rendered: " .. el.text)
			end
			if string.find(el.text, "`core.listing_model`", 1, true) ~= nil then
				error("raw markdown inline code rendered: " .. el.text)
			end
		end
	end
end)

t.screen("inspector toggles open and closed on desktop run screen", function(app)
	app:desktop()
	app:open("run")

	local details_toggle = assert(ui.find_button(app, "Details", 540), "missing Details toggle")
	app:assert_visible(details_toggle.id)
	t.equal(has_text_substr(app, "Status ·", 244, 540), true, "desktop inspector starts open")

	ui.click(app, details_toggle.id)
	t.equal(has_text_substr(app, "Status ·", 244, 540), false, "clicking Details hides inspector")
	app:assert_layout_clean()

	ui.click_button(app, "Details", 244)
	t.equal(has_text_substr(app, "Status ·", 244, 540), true, "clicking Details re-opens inspector")
	app:assert_layout_clean()
end)

t.screen("ask screen renders plugin composer answer and submits PluginAct", function(app)
	app:desktop()
	app:open("ask")
	app:assert_layout_clean()
	app:take_events()

	-- Typing in the composer while heiko-ask waits for a free-form answer
	-- dispatches the plugin's COMPOSER_ANSWER action instead of a plain Say.
	local answer_text = "Use exponential backoff with jitter"
	app:click("composer-input")
	app:type(answer_text)
	app:click("composer-submit")

	local events = app:take_events()
	local matched_act = nil
	local saw_say = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" then
			if ev.Say ~= nil then
				saw_say = true
			end
			if ev.PluginAct ~= nil then
				matched_act = ev.PluginAct
			end
		end
	end
	t.equal(saw_say, false, "ask composer answer must not emit plain WorkspaceEvent::Say")
	t.equal(matched_act ~= nil, true, "ask composer answer must emit WorkspaceEvent::PluginAct")
	t.equal(matched_act.plugin, "heiko-luau-plugins", "PluginAct targets heiko-luau-plugins")
	local action = matched_act.action
	t.equal(type(action), "table", "PluginAct carries structured action payload")
	t.equal(action.act, "action", "PluginAct carries run action envelope")
	t.equal(action.plugin, "heiko-ask", "PluginAct targets heiko-ask plugin")
	t.equal(action.action, "own", "PluginAct dispatches heiko-ask 'own' answer action")
	t.equal(action.run, "retry-after", "PluginAct targets the active ask run")
	t.equal(type(action.args), "table", "PluginAct carries action args")
	t.equal(action.args.text, answer_text, "PluginAct carries the submitted answer text")
	app:assert_layout_clean()
end)

t.screen("goal screens render inspector and composer band plugin points cleanly", function(app)
	app:desktop()
	for _, name in ipairs({ "goal", "goal-met", "goal-stopped" }) do
		app:open(name)
		t.equal(has_text_substr(app, "Status ·", 244, 540), true, "desktop inspector renders on " .. name)
		app:assert_layout_clean()
	end

	app:phone()
	for _, name in ipairs({ "goal", "goal-met", "goal-stopped" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)
