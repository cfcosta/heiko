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

	-- Clear the persisted composer draft and test /models navigation.
	app:click("composer-input")
	for _ = 1, #"/goal " do
		app:key("backspace")
	end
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

t.screen("composer effort picker defaults to medium, omits auto, and carries selection into NewRun", function(app)
	local function assert_absent(id)
		for _, el in ipairs(app:elements()) do
			if el.id == id then
				error("expected element " .. id .. " to be absent")
			end
		end
	end

	app:desktop()
	app:open("new-run")
	app:take_events()

	app:assert_visible("composer-effort-picker")
	app:assert_text("medium")
	app:click("composer-effort-picker")
	app:assert_visible("effort-picker-popover")
	assert_absent("pick-effort-auto")
	app:assert_visible("pick-effort-low")
	app:assert_visible("pick-effort-medium")
	app:assert_visible("pick-effort-high")
	app:assert_visible("pick-effort-max")
	app:assert_layout_clean()

	app:click("pick-effort-high")
	app:assert_text("high")
	local set_events = app:take_events()
	local saw_default = false
	for _, ev in ipairs(set_events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			saw_default = true
			t.equal(ev.SetDefaultModel.choice.effort, "high", "SetDefaultModel carries high effort")
		end
	end
	t.equal(saw_default, true, "picking effort emits SetDefaultModel")

	app:click("composer-input")
	app:type("Deep architecture review")
	app:click("composer-submit")
	local run_events = app:take_events()
	local saw_new_run = false
	for _, ev in ipairs(run_events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			saw_new_run = true
			t.equal(ev.NewRun.model.effort, "high", "NewRun carries selected high effort")
		end
	end
	t.equal(saw_new_run, true, "submitting emits NewRun")
end)

t.screen("new run defaults to medium reasoning effort without opening picker", function(app)
	app:desktop()
	app:open("new-run")
	app:take_events()

	app:click("composer-input")
	app:type("Default effort check")
	app:click("composer-submit")
	local run_events = app:take_events()
	local saw_new_run = false
	for _, ev in ipairs(run_events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			saw_new_run = true
			t.equal(ev.NewRun.model.effort, "medium", "NewRun defaults to medium effort")
		end
	end
	t.equal(saw_new_run, true, "submitting emits NewRun")
end)

t.screen("composer issue picker attaches selected issue to NewRun", function(app)
	app:desktop()
	app:open("new-run")
	app:take_events()

	app:assert_visible("composer-issue-picker")
	app:click("composer-issue-picker")
	app:assert_visible("issue-picker-popover")
	app:assert_visible("pick-issue-is-14cd")
	app:assert_layout_clean()

	app:click("pick-issue-is-14cd")
	app:assert_text("is-14cd")

	app:click("composer-input")
	app:type("Implement issue fix")
	app:click("composer-submit")

	local events = app:take_events()
	local attached_issue = nil
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			attached_issue = ev.NewRun.issue
		end
	end
	t.equal(attached_issue, "is-14cd", "NewRun carries the selected issue id")
end)

t.screen("composer @ mention picker inserts repository mention into prompt", function(app)
	app:desktop()
	app:open("new-run")

	app:assert_visible("composer-mention-btn")
	app:click("composer-mention-btn")
	app:assert_visible("mention-popover")
	app:assert_layout_clean()

	-- Click the first visible mention-repo-* item.
	local repo_btn = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 13) == "mention-repo-" then
			repo_btn = el
			break
		end
	end
	t.equal(repo_btn ~= nil, true, "mention popover lists at least one repository")
	local repo_name = string.sub(repo_btn.id, 14)
	app:click(repo_btn.id)
	app:assert_text("@" .. repo_name)
	app:assert_layout_clean()
end)

t.screen("composer Save for later dispatches heiko-issues save action", function(app)
	app:desktop()
	app:open("new-run")
	app:take_events()

	app:click("composer-input")
	app:type("Follow up on cache eviction")
	app:assert_visible("composer-save-later")
	app:click("composer-save-later")

	local events = app:take_events()
	local saw_save = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil then
			saw_save = true
		end
	end
	t.equal(saw_save, true, "Save for later emits PluginAct to create an issue")
	app:assert_layout_clean()
end)

t.screen("Fork button on active run emits WorkspaceEvent::Fork", function(app)
	app:desktop()
	app:open("run")
	app:take_events()

	app:click("composer-input")
	app:type("Try alternative lock-free design")
	app:assert_visible("btn-fork")
	app:click("btn-fork")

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
	app:assert_visible("inspector-events-toggle")

	-- Open Events drawer and verify events list renders cleanly.
	app:click("inspector-events-toggle")
	app:assert_visible("inspector-events-list")
	app:assert_layout_clean()

	-- Collapse Events drawer back closed.
	app:click("inspector-events-toggle")
	app:assert_layout_clean()
end)

t.screen("composer popovers are mutually exclusive and dismiss on Escape", function(app)
	local function assert_absent(id)
		for _, el in ipairs(app:elements()) do
			if el.id == id then
				error("expected element " .. id .. " to be closed")
			end
		end
	end

	app:desktop()
	app:open("new-run")

	-- Opening Model then Effort closes Model automatically.
	app:click("composer-model-picker")
	app:assert_visible("model-picker-popover")

	app:click("composer-effort-picker")
	app:assert_visible("effort-picker-popover")
	assert_absent("model-picker-popover")

	-- Switching to Issue closes Effort automatically.
	app:click("composer-issue-picker")
	app:assert_visible("issue-picker-popover")
	assert_absent("effort-picker-popover")

	-- Escape dismisses the active popover cleanly.
	app:key("Escape")
	assert_absent("issue-picker-popover")
	app:assert_layout_clean()
end)
