-- New run submission, model, effort, speed, and composer pickers and commands.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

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

t.screen("model selection on New run opens picker and changes default model", function(app)
	app:desktop()
	app:open("new-run")
	app:assert_visible("composer-model-picker")

	app:click("composer-model-picker")
	app:assert_visible("model-picker-popover")

	-- Pick a model option from the popover.
	local picked = nil
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 11) == "pick-model-" then
			picked = el
		end
	end
	t.equal(picked ~= nil, true, "model picker lists selectable models")

	app:take_events()
	app:click(picked.id)
	local events = app:take_events()
	local updated = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			t.equal(ev.SetDefaultModel.choice.model, picked.text, "SetDefaultModel uses the picked model")
			updated = true
		end
	end
	t.equal(updated, true, "picking a model emits SetDefaultModel")
	app:assert_text(picked.text)
end)

t.screen("composer speed follows the model catalog and is independent of effort", function(app)
	local function absent(id)
		for _, el in ipairs(app:elements()) do
			t.equal(el.id == id, false, id .. " is absent")
		end
	end

	app:fresh()
	app:seed_catalog({
		signed_in = true,
		chatgpt_connected = true,
		pull_requests = true,
		default_model = "gpt-6.2-sol",
		models = {
			{ id = "gpt-6.2-sol", provider = "ChatGPT", speeds = { "fast", "ultrafast" } },
			{ id = "gpt-6.2-astra", provider = "ChatGPT", speeds = { "fast" } },
			{ id = "gpt-6.2-luna", provider = "ChatGPT" },
		},
		projects = {
			{ id = "acme", name = "acme", repos = { { name = "acme/api", branch = "main" } } },
		},
	})
	app:click("Get started")
	app:click("Continue")
	app:click("Skip for now")
	app:assert_route("NewRun")
	app:click("composer-speed-picker")
	app:assert_visible("speed-picker-popover")
	app:assert_visible("pick-speed-standard")
	app:assert_visible("pick-speed-fast")
	app:assert_visible("pick-speed-ultrafast")
	app:assert_layout_clean()

	app:take_events()
	app:click("pick-speed-ultrafast")
	local selected = nil
	for _, ev in ipairs(app:take_events()) do
		if type(ev) == "table" and ev.SetDefaultModel ~= nil then
			selected = ev.SetDefaultModel.choice
		end
	end
	t.equal(selected ~= nil, true, "changing speed persists the choice")
	t.equal(selected.model, "gpt-6.2-sol")
	t.equal(selected.effort, "medium")
	t.equal(selected.speed, "ultrafast")

	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-astra")
	app:assert_text("Standard")
	app:click("composer-speed-picker")
	absent("pick-speed-ultrafast")
	app:click("pick-speed-fast")
	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-luna")
	absent("composer-speed-picker")
	app:click("composer-model-picker")
	app:click("pick-model-gpt-6.2-sol")
	app:click("composer-speed-picker")
	app:click("pick-speed-ultrafast")
	app:phone()
	app:assert_hittable("composer-speed-picker")
	app:assert_layout_clean()
	app:click("composer-effort-picker")
	app:click("pick-effort-high")
	app:click("composer-input")
	app:type("Check the architecture")
	app:take_events()
	app:click("composer-submit")
	local started = nil
	for _, ev in ipairs(app:take_events()) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			started = ev.NewRun
		end
	end
	t.equal(started ~= nil, true, "submitting starts the run")
	t.equal(started.model.model, "gpt-6.2-sol")
	t.equal(started.model.effort, "high")
	t.equal(started.model.speed, "ultrafast")

	app:seed_run({
		id = "speed-previous-turn",
		project = "acme",
		title = "A previous turn",
		model = "gpt-6.2-luna",
		phase = "Done",
	})
	app:desktop()
	app:open("inbox")
	ui.click_button(app, "A previous turn")
	app:assert_visible("composer-speed-picker")
	local model_label = nil
	for _, el in ipairs(app:elements()) do
		if el.id == "composer-model-picker" then
			model_label = el.text
		end
	end
	t.equal(model_label, "gpt-6.2-sol", "the composer names the model for the next turn")
	app:click("composer-input")
	app:type("Continue the review")
	app:take_events()
	app:click("composer-submit")
	local followup = nil
	for _, ev in ipairs(app:take_events()) do
		if type(ev) == "table" and ev.Say ~= nil then
			followup = ev.Say
		end
	end
	t.equal(followup ~= nil, true, "submitting a follow-up emits Say")
	t.equal(followup.model.model, "gpt-6.2-sol")
	t.equal(followup.model.speed, "ultrafast")
end)

t.screen("creating a run from NewRun auto-navigates to the created run on HostUpdate::Run", function(app)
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
			{ id = "acme", name = "acme", repos = { { name = "acme/api", branch = "main" } } },
		},
	})
	app:click("Get started")
	app:click("Continue")
	app:click("Skip for now")
	app:assert_route("NewRun")
	app:take_events()

	app:click("composer-input")
	app:type("Add healthcheck endpoint")
	app:click("composer-submit")
	local request = nil
	for _, ev in ipairs(app:take_events()) do
		if type(ev) == "table" and ev.NewRun ~= nil then
			request = ev.NewRun.request
		end
	end
	t.equal(request ~= nil, true, "NewRun carries its launch request")

	-- Simulate the host creating the run and sending HostUpdate::Run,
	-- echoing the request so this interface opens it.
	app:seed_run({
		id = "created-run-1",
		title = "Add healthcheck endpoint",
		project = "acme",
		model = "gpt-6.2-sol",
		prompt = "Add healthcheck endpoint",
		request = request,
	})
	app:assert_route('Run(RunId("created-run-1"))')
	app:assert_layout_clean()
end)
