-- Agent Keys page and inspector preview through trusted native secret controls (#364).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button = ui.click_button

local CANARY_ADD = "sk-agent-keys-canary-364-add-never-leak"
local CANARY_REPLACE = "sk-agent-keys-canary-364-replace-never-leak"
local CANARY_CANCEL = "sk-agent-keys-canary-364-cancel-never-leak"
local CANARY_INJECTED = "sk-agent-keys-canary-364-injected-never-leak"
local empty = json.decode("[]")

local function agent_entry(name, chat, secrets)
	return {
		name = name,
		purpose = "Manage " .. name,
		status = { state = "waiting" },
		triggers = empty,
		versions = empty,
		used_today = 0,
		cap_today = 1000000,
		queued = 0,
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = secrets,
		notices = empty,
		scheduled = empty,
	}
end

local function make_run(id, project)
	return {
		id = id,
		title = id,
		agent = "coder",
		model = "gpt-6-luna",
		project = project,
		status = "Running",
		turn = 1,
		items = empty,
		plan = empty,
		limits = { elapsed = { secs = 0, nanos = 0 } },
		usage = { tokens = 0, cost = 0, plugin_cost = 0 },
		context = { used = 0 },
		plugins = empty,
		children = empty,
		origin = "Root",
		started = "just now",
		log = empty,
		cost_before = 0,
	}
end

local function publish_agents(app, triage_secrets, release_secrets)
	app:host_update({
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = {
				{ id = "home", name = "Home", repos = empty, hidden = false },
				{
					id = "proj-triage",
					name = "triage-bot",
					repos = empty,
					hidden = false,
					plugins = { ["heiko-agents"] = { agent = "triage-bot" } },
				},
				{
					id = "proj-release",
					name = "release-bot",
					repos = empty,
					hidden = false,
					plugins = { ["heiko-agents"] = { agent = "release-bot" } },
				},
			},
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			plugin_data = {
				["heiko-agents"] = {
					agents = {
						agent_entry("triage-bot", "agent-pr-triage", triage_secrets),
						agent_entry("release-bot", "run-release", release_secrets),
					},
				},
			},
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	})
	app:host_update({ Run = make_run("agent-pr-triage", "proj-triage") })
	app:host_update({ Run = make_run("run-release", "proj-release") })
end

local function assert_no_canary(app, canary)
	for _, el in ipairs(app:elements()) do
		assert(not string.find(el.text, canary, 1, true), "secret canary exposed in element text")
		assert(not string.find(el.id, canary, 1, true), "secret canary exposed in element id")
	end
end

local function take_agent_acts(app)
	local out = {}
	for _, act in ipairs(ui.events(app, "PluginAct")) do
		if act.plugin == "heiko-agents" then
			table.insert(out, act.action)
		end
	end
	return out
end

local function open_triage_chat(app)
	local elements = app:elements()
	local row_idx = nil
	for index, el in ipairs(elements) do
		if el.text == "triage-bot" and el.x >= 244 then
			row_idx = index
		end
	end
	assert(row_idx ~= nil, "missing triage-bot row on agents overview")
	for index = row_idx + 1, #elements do
		local el = elements[index]
		if el.kind == "button" and el.text == "Open chat" and el.x >= 244 then
			app:click(el.id)
			return
		end
	end
	error("missing Open chat button for triage-bot")
end

t.screen("client_agent_keys adds replaces cancels and removes through trusted slot", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("agents")
	publish_agents(
		app,
		{
			{ name = "github", set = true, value = CANARY_INJECTED },
			{ name = "linear", set = false },
		},
		{
			{ name = "github", set = true },
		}
	)
	open_triage_chat(app)
	app:take_events()

	ui.assert_default_root(app)
	assert_no_canary(app, CANARY_INJECTED)
	app:assert_text("github")
	app:assert_layout_clean()

	-- Open full Keys page from inspector preview.
	click_button(app, "Manage keys")
	app:assert_text("triage-bot / Keys")
	app:assert_layout_clean()

	-- Add a new key through the trusted native slot.
	app:take_events()
	click_button(app, "Add key")
	app:assert_hittable("agent-keys-name-input")
	app:click("agent-keys-name-input")
	app:type("slack")
	app:assert_hittable("agent-keys-value-input")
	app:click("agent-keys-value-input")
	app:type(CANARY_ADD)
	assert_no_canary(app, CANARY_ADD)
	click_button(app, "Save key")

	local added = take_agent_acts(app)
	t.equal(#added, 1, "add key emits one PluginAct")
	t.equal(added[1], {
		act = "set_secret",
		agent = "triage-bot",
		name = "slack",
		value = CANARY_ADD,
	})
	assert_no_canary(app, CANARY_ADD)

	-- Refresh catalog and verify safe status only.
	publish_agents(
		app,
		{
			{ name = "github", set = true },
			{ name = "linear", set = false },
			{ name = "slack", set = true },
		},
		{
			{ name = "github", set = true },
		}
	)
	app:assert_text("slack")
	assert_no_canary(app, CANARY_ADD)
	app:assert_layout_clean()

	-- Replace existing key.
	app:take_events()
	click_button(app, "Replace")
	app:assert_hittable("agent-keys-value-input")
	app:click("agent-keys-value-input")
	app:type(CANARY_REPLACE)
	assert_no_canary(app, CANARY_REPLACE)
	click_button(app, "Save key")

	local replaced = take_agent_acts(app)
	t.equal(#replaced, 1, "replace key emits one PluginAct")
	t.equal(replaced[1], {
		act = "set_secret",
		agent = "triage-bot",
		name = "github",
		value = CANARY_REPLACE,
	})
	assert_no_canary(app, CANARY_REPLACE)

	-- Cancel entry emits zero actions and hides input.
	publish_agents(
		app,
		{
			{ name = "github", set = true },
			{ name = "slack", set = true },
		},
		{
			{ name = "github", set = true },
		}
	)
	app:take_events()
	click_button(app, "Add key")
	app:click("agent-keys-name-input")
	app:type("pagerduty")
	app:click("agent-keys-value-input")
	app:type(CANARY_CANCEL)
	assert_no_canary(app, CANARY_CANCEL)
	click_button(app, "Cancel")
	t.equal(#take_agent_acts(app), 0, "cancel must not emit PluginAct")
	ui.assert_not_hittable(app, "agent-keys-value-input", "cancel must close secret input")

	-- Remove key through native confirmation.
	app:take_events()
	click_button(app, "Remove")
	t.equal(#take_agent_acts(app), 0, "request_remove must require confirmation")
	click_button(app, "Confirm remove")
	local removed = take_agent_acts(app)
	t.equal(#removed, 1, "confirm remove emits one PluginAct")
	t.equal(removed[1], {
		act = "remove_secret",
		agent = "triage-bot",
		name = "github",
	})
end)

t.screen("client_agent_keys cancels cleanly on navigation and never leaks secret canaries", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("agents")
	publish_agents(
		app,
		{
			{ name = "github", set = true, value = CANARY_INJECTED },
		},
		{
			{ name = "github", set = true },
		}
	)
	open_triage_chat(app)
	app:take_events()

	click_button(app, "Manage keys")
	click_button(app, "Add key")
	app:click("agent-keys-name-input")
	app:type("deploy")
	app:click("agent-keys-value-input")
	app:type(CANARY_CANCEL)
	assert_no_canary(app, CANARY_CANCEL)

	-- Navigating away before confirm cancels entry with zero emitted actions.
	click_button(app, "Back")
	t.equal(#take_agent_acts(app), 0, "navigating away must not emit PluginAct")
	assert_no_canary(app, CANARY_CANCEL)
	assert_no_canary(app, CANARY_INJECTED)
	ui.assert_not_hittable(app, "agent-keys-value-input", "navigation must close secret input")
end)
