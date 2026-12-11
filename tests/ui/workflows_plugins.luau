-- Interactive workflow tests for Plugins, Models/ChatGPT states,
-- Agents, Memory/Constitution/Suggestions/MCP, and Phones/Pairing.
local heiko = require("heiko")
local t = heiko.test

t.screen("plugins directory opens multiple built-in plugin pages cleanly", function(app)
	app:desktop()
	app:open("plugins")
	app:assert_route("Plugins")
	app:assert_layout_clean()

	-- Collect every visible plugin row button on the Plugins screen and click through them.
	local plugin_keys = {}
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.id, 1, 7) == "plugin-" then
			table.insert(plugin_keys, el.id)
		end
	end
	t.equal(#plugin_keys >= 3, true, "Plugins screen lists at least 3 plugins")

	local limit = math.min(#plugin_keys, 6)
	for i = 1, limit do
		local key = plugin_keys[i]
		app:open("plugins")
		app:assert_visible(key)
		app:click(key)
		app:assert_layout_clean()
	end
end)

t.screen("plugin feature screens render cleanly across desktop and phone", function(app)
	local plugin_screens = {
		"memory",
		"memory-you",
		"memory-note",
		"memory-block",
		"memory-import-setup",
		"memory-import-banner",
		"constitution",
		"suggestions",
		"mcp",
		"skills",
		"ledger",
		"plugins-memory",
		"plugins-compaction",
		"plugins-yours",
		"plugins-yours-entry",
	}

	app:desktop()
	for _, name in ipairs(plugin_screens) do
		app:open(name)
		app:assert_layout_clean()
	end

	app:resize(720, 600)
	for _, name in ipairs({
		"memory",
		"memory-you",
		"memory-note",
		"memory-block",
		"memory-import-setup",
		"memory-import-banner",
		"plugins-memory",
	}) do
		app:open(name)
		app:assert_layout_clean()
	end

	app:phone()
	for _, name in ipairs({ "memory", "memory-you", "memory-note", "memory-block", "constitution", "suggestions", "mcp", "skills" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)

t.screen("agents plugin overview, new agent, conversation, and home screens work cleanly", function(app)
	app:desktop()
	for _, name in ipairs({ "agents", "agent", "agent-new", "agents-home" }) do
		app:open(name)
		app:assert_layout_clean()
	end

	app:open("agent")
	app:assert_text("pr-triage")
	app:assert_layout_clean()
end)

t.screen("chatgpt onboarding states render cleanly and sign-in emits PluginAct", function(app)
	app:desktop()

	-- Signed out state has "Continue with ChatGPT →" button that emits PluginAct.
	app:open("model")
	app:assert_text("ChatGPT")
	app:assert_visible("Continue with ChatGPT →")
	app:assert_layout_clean()
	app:take_events()
	app:click("Continue with ChatGPT →")
	local events = app:take_events()
	local saw_chatgpt_act = false
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-chatgpt" then
			saw_chatgpt_act = true
		end
	end
	t.equal(saw_chatgpt_act, true, "clicking Continue with ChatGPT emits heiko-chatgpt PluginAct")

	-- Other ChatGPT plan states render without layout issues.
	for _, name in ipairs({ "plan-signing-in", "model-signed-in", "plan-declined", "not-eligible" }) do
		app:open(name)
		app:assert_layout_clean()
	end

	-- GitHub onboarding states also render cleanly.
	for _, name in ipairs({ "github", "token", "github-signed-in" }) do
		app:open(name)
		app:assert_layout_clean()
	end
end)

t.screen("phones and all pairing steps render cleanly on desktop and phone", function(app)
	local steps = {
		{ screen = "pair", text = "Pair with your computer" },
		{ screen = "pair-scan", text = "Scan pairing code" },
		{ screen = "pair-address", text = "Enter computer address" },
		{ screen = "pair-paired", text = "Paired" },
		{ screen = "pair-unreachable", text = "Computer unreachable" },
	}

	app:desktop()
	app:open("phones")
	app:assert_layout_clean()
	for _, s in ipairs(steps) do
		app:open(s.screen)
		app:assert_text(s.text)
		app:assert_layout_clean()
	end

	app:phone()
	app:open("phones")
	app:assert_layout_clean()
	for _, s in ipairs(steps) do
		app:open(s.screen)
		app:assert_text(s.text)
		app:assert_layout_clean()
	end
end)
