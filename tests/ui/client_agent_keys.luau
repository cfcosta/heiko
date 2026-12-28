-- Agent Keys page and inspector preview through trusted native secret controls (#364).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local make_run = fixtures.live_run
local assert_no_canary = ui.assert_no_canary
local click_button = ui.click_button

local CANARY_ADD = "sk-agent-keys-canary-364-add-never-leak"
local CANARY_REPLACE = "sk-agent-keys-canary-364-replace-never-leak"
local CANARY_CANCEL = "sk-agent-keys-canary-364-cancel-never-leak"
local CANARY_INJECTED = "sk-agent-keys-canary-364-injected-never-leak"
local empty = json.decode("[]")

local function agent_entry(name, chat, secrets)
	return {
		id = fixtures.actor(name),
		name = name,
		purpose = "Manage " .. name,
		status = { state = "waiting" },
		triggers = empty,
		versions = empty,
		used_today = 0,
		grant = { since = 86400, tokens = 0 },
		daily_cap = 1000000,
		queued = 0,
		model = "gpt-6-luna",
		effort = "low",
		chat = chat,
		secrets = secrets,
		secret_value = CANARY_INJECTED,
		notices = empty,
		scheduled = empty,
	}
end

local function publish_agents(app, triage_secrets, release_secrets)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners({
			{ id = "personal", name = "Home" },
			{
				id = fixtures.scope("triage-bot"),
				name = "triage-bot",

			},
			{
				id = fixtures.scope("release-bot"),
				name = "release-bot",

			},
		}),
		plugin_data = {
			["heiko-agents"] = {
				agents = {
					agent_entry("triage-bot", "agent-pr-triage", triage_secrets),
					agent_entry("release-bot", "run-release", release_secrets),
				},
			},
		},
	}))
	app:host_update({ Run = make_run("agent-pr-triage", fixtures.scope("triage-bot")) })
	app:host_update({ Run = make_run("run-release", fixtures.scope("release-bot")) })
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
		if el.kind == "button" and el.text == "Open triage-bot" and el.x >= 244 then
			app:click(el.id)
			return
		end
	end
	error("missing Open button for triage-bot")
end

t.screen("client_agent_keys adds replaces cancels and removes through trusted slot", function(app)
	app:desktop()
	app:open("client-inbox")
	app:open("agents")
	publish_agents(
		app,
		{
			github = true,
			linear = false,
		},
		{
			github = true,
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
	app:type("not:valid")
	app:click("agent-keys-value-input")
	app:type(CANARY_ADD)
	click_button(app, "Save key")
	t.equal(#app:take_events(), 0, "reject a name the key store cannot accept")
	assert_no_canary(app, CANARY_ADD)
	click_button(app, "Cancel")
	click_button(app, "Add key")
	app:click("agent-keys-name-input")
	app:type("slack")
	app:assert_hittable("agent-keys-value-input")
	app:click("agent-keys-value-input")
	app:type(CANARY_ADD)
	assert_no_canary(app, CANARY_ADD)
	click_button(app, "Save key")

	local added = ui.plugin_actions(app, "heiko-agents")
	t.equal(#added, 1, "add key emits one PluginAct")
	t.equal(added[1], {
		act = "set_secret",
		agent = fixtures.actor("triage-bot"),
		name = "slack",
		value = CANARY_ADD,
	})
	assert_no_canary(app, CANARY_ADD)

	-- Refresh catalog and verify safe status only.
	publish_agents(
		app,
		{
			github = true,
			linear = false,
			slack = true,
		},
		{
			github = true,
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

	local replaced = ui.plugin_actions(app, "heiko-agents")
	t.equal(#replaced, 1, "replace key emits one PluginAct")
	t.equal(replaced[1], {
		act = "set_secret",
		agent = fixtures.actor("triage-bot"),
		name = "github",
		value = CANARY_REPLACE,
	})
	assert_no_canary(app, CANARY_REPLACE)

	-- Cancel entry emits zero actions and hides input.
	publish_agents(
		app,
		{
			github = true,
			slack = true,
		},
		{
			github = true,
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
	t.equal(#ui.plugin_actions(app, "heiko-agents"), 0, "cancel must not emit PluginAct")
	ui.assert_not_hittable(app, "agent-keys-value-input", "cancel must close secret input")

	-- Remove key through native confirmation.
	app:take_events()
	click_button(app, "Remove")
	t.equal(#ui.plugin_actions(app, "heiko-agents"), 0, "request_remove must require confirmation")
	click_button(app, "Confirm remove")
	local removed = ui.plugin_actions(app, "heiko-agents")
	t.equal(#removed, 1, "confirm remove emits one PluginAct")
	t.equal(removed[1], {
		act = "remove_secret",
		agent = fixtures.actor("triage-bot"),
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
			github = true,
		},
		{
			github = true,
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
	t.equal(#ui.plugin_actions(app, "heiko-agents"), 0, "navigating away must not emit PluginAct")
	assert_no_canary(app, CANARY_CANCEL)
	assert_no_canary(app, CANARY_INJECTED)
	ui.assert_not_hittable(app, "agent-keys-value-input", "navigation must close secret input")
end)
