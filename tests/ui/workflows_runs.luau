-- End-to-end run lifecycle, composer, slash commands, steering, cancel,
-- inbox, history, and live streaming workflows (`t.screen`).
local heiko = require("heiko")
local t = heiko.test

t.screen("starting a new run from composer emits NewRun with prompt and active model", function(app)
	app:desktop()
	app:open("new-run")
	app:assert_visible("composer-input")
	app:assert_visible("composer-submit")

	app:click("composer-input")
	app:type("Fix retry backoff jitter")
	app:assert_text("Fix retry backoff jitter")

	app:take_events()
	app:click("composer-submit")
	local events = app:take_events()
	local started = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			started = ev.NewRun
		end
	end
	t.equal(started ~= nil, true, "submitting New run emits WorkspaceEvent::NewRun")
	t.equal(started.prompt, "Fix retry backoff jitter", "NewRun carries typed prompt")
	app:assert_layout_clean()
end)

t.screen("slash commands popover opens on slash and applies /models and /goal", function(app)
	app:desktop()
	app:open("new-run")

	app:click("composer-input")
	app:type("/")
	app:assert_visible("slash-popover")
	app:assert_visible("slash-goal")
	app:assert_visible("slash-models")

	app:click("slash-goal")
	app:assert_text("/goal ")

	-- Clear and test /models navigation.
	app:open("new-run")
	app:click("composer-input")
	app:type("/")
	app:assert_visible("slash-models")
	app:click("slash-models")
	t.equal(app:route(), "Models", "clicking /models navigates to Models screen")
	app:assert_layout_clean()
end)

t.screen("steering and canceling an active run emits Say and Cancel events", function(app)
	app:desktop()
	app:open("run")
	app:assert_visible("composer-input")
	app:assert_visible("run-stop-btn")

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
	app:click("run-stop-btn")
	local cancel_events = app:take_events()
	local canceled = false
	for _, ev in ipairs(cancel_events) do
		if type(ev) == "table" and ev.Cancel ~= nil then
			canceled = true
		end
	end
	t.equal(canceled, true, "clicking Cancel the run emits WorkspaceEvent::Cancel")
end)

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

t.screen("history rows navigate to the clicked run", function(app)
	app:desktop()
	app:open("history")
	app:assert_layout_clean()

	local first_row = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 12) == "history-run-" then
			first_row = el
			break
		end
	end
	t.equal(first_row ~= nil, true, "history lists clickable runs")

	local run_id = string.sub(first_row.id, 13)
	app:click(first_row.id)
	t.equal(app:route(), 'Run(RunId("' .. run_id .. '"))', "clicking history row opens that run")
	app:assert_layout_clean()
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
