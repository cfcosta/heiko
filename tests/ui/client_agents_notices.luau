-- Ported agent questions and notes by notice identity (#361).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local fixtures = require("fixtures")
local has_text, require_client_root = ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local question = "0199b283-f06a-722b-8c75-476700ee0009"
local note = "0199b283-f06a-722b-8c75-476700ee0010"
local shared = "0199b283-f06a-722b-8c75-476700ee0011"
local timer = "0199b283-f06a-722b-8c75-476700ee0012"

local function notice_entry(id, at, text, choices)
	return {
		id = id,
		at = at,
		text = text,
		kind = if choices == nil then "note" elseif #choices == 0 then "free_text" else "choices",
		choices = if choices and #choices > 0 then choices else nil,
	}
end

local function agent_entry(name, notices)
	return {
		id = fixtures.actor(name),
		name = name,
		purpose = "Agent " .. name,
		status = { state = "waiting" },
		triggers = empty,
		used_today = 0,
		grant = { since = 86400, tokens = 0 },
		daily_cap = 1000000,
		queued = 0,
		model = "gpt-6-luna",
		effort = "low",
		chat = "run-" .. name,
		secrets = { "API_KEY" },
		notices = notices,
		scheduled = empty,
	}
end

local function publish(app, agents)
	app:host_update(fixtures.catalog({
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Home" },
		}),
		plugin_data = {
			["heiko-agents"] = { agents = agents },
		},
	}))
end

local function find_notice_button(app, agent_name, button_label, min_x)
	local elements = app:elements()
	local row_idx = nil
	for index, el in ipairs(elements) do
		if el.text == agent_name and (min_x == nil or el.x >= min_x) then
			row_idx = index
			break
		end
	end
	if row_idx == nil then
		return nil
	end
	for index = row_idx + 1, #elements do
		local el = elements[index]
		if el.kind == "button" and el.text == button_label and (min_x == nil or el.x >= min_x) then
			return el
		end
	end
	return nil
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("client_agents_notices " .. mode .. " binds repository access to the requested checkout and agent", function(app)
		app[mode](app)
		app:open("client-home")
		app:open("agents")
		local reason = "Allow local changes to fix login?"
		local function request(name, repo, listing)
			return agent_entry(name, { {
				id = shared, at = 1700000001, kind = "repository", text = reason,
				request = { repo = repo, listing = listing, via = json.null },
			} })
		end
		local function decide(label, name, decision)
			app:scroll_into_view(assert(ui.button_id(app, label), label))
			app:take_events()
			ui.click_button(app, label)
			local events = ui.events(app, "PluginAct")
			t.equal(#events, 1)
			t.equal(events[1].plugin, "heiko-agents")
			t.equal(events[1].action, { act = "for", agent = fixtures.actor(name), operation = { repository = { notice = shared, decision = decision } } })
			return assert(events[1].request)
		end

		publish(app, { agent_entry("beta", { notice_entry(shared, 1700000001, reason, empty) }) })
		require_client_root(app)
		app:assert_text(reason)
		t.equal(ui.button_id(app, "Clone and allow"), nil)
		t.equal(ui.button_id(app, "Allow local changes"), nil)
		t.equal(ui.button_id(app, "Decline"), nil)

		local alpha = request("alpha", "acme/api", { kind = "unlisted" })
		publish(app, { alpha })
		app:assert_text("acme/api")
		app:assert_text("Can I clone this repository, change it and run commands there as you?")
		app:assert_text("Access lasts until you turn it off in Agent settings. GitHub permissions stay the same.")
		app:assert_layout_clean()
		local first = decide("Clone and allow", "alpha", "allow")
		t.equal(ui.button_id(app, "Clone and allow"), nil)
		t.equal(ui.button_id(app, "Decline"), nil)
		app:host_update({ PluginActionFinished = {
			plugin = "heiko-agents", request = first, error = "Check your GitHub connection.",
		} })
		app:assert_text("Check your GitHub connection.")
		local retry = decide("Clone and allow", "alpha", "allow")
		assert(retry ~= first)

		local beta = request("beta", "other/api", {
			kind = "registered", id = "repo-1", version = "8b984bd1-2325-4f28-a310-d6c26507c4fc",
		})
		publish(app, { beta })
		app:host_update({ PluginActionFinished = { plugin = "heiko-agents", request = retry } })
		app:assert_text("other/api")
		app:assert_text("Can I make changes here and run commands as you?")
		t.equal(ui.button_id(app, "Clone and allow"), nil)
		assert(ui.button_id(app, "Allow local changes"))
		app:assert_layout_clean()
		decide("Decline", "beta", "decline")
	end)

	t.screen(
		"client_agents_notices "
			.. mode
			.. " answers, dismisses, retains rejected draft, and converges across Overview and Inbox",
		function(app)
			app[mode](app)
			local min_x = mode == "desktop" and 244 or nil
			app:open("client-home")
			app:open("agents")
			publish(app, {
				agent_entry("alpha", {
					notice_entry(question, 1700000001, "Deploy to production now?", { "Yes", "Wait" }),
				}),
				agent_entry("beta", {
					notice_entry(question, 1700000002, "Deploy to production now?", empty),
				}),
				agent_entry("gamma", {
					notice_entry(note, 1700000003, "Nightly build completed.", nil),
				}),
			})
			app:take_events()

			require_client_root(app)
			app:assert_layout_clean()
			t.equal(has_text(app, "Deploy to production now?", min_x), true)
			t.equal(has_text(app, "Nightly build completed.", min_x), true)

			-- 1. Answer alpha's choices question -> exact PluginAct targeting (alpha, q-1).
			local yes_btn = find_notice_button(app, "alpha", "Yes", min_x)
			assert(yes_btn ~= nil, "expected Yes button for alpha")
			app:assert_hittable(yes_btn.id)
			app:click(yes_btn.id)
			local alpha_events = app:take_events()
			t.equal(#alpha_events, 1)
			t.equal(alpha_events[1].PluginAct.plugin, "heiko-agents")
			t.equal(alpha_events[1].PluginAct.action, { act = "for", agent = fixtures.actor("alpha"), operation = { answer = { notice = question,
				answer = "Yes" } } })
			local alpha_req = alpha_events[1].PluginAct.request
			assert(type(alpha_req) == "string" and #alpha_req > 0, "expected request id for alpha answer")

			-- 2. Dismiss gamma's note -> exact Dismiss PluginAct targeting (gamma, n-1).
			local dismiss_btn = find_notice_button(app, "gamma", "Dismiss", min_x)
			assert(dismiss_btn ~= nil, "expected Dismiss button for gamma")
			app:assert_hittable(dismiss_btn.id)
			app:click(dismiss_btn.id)
			local gamma_events = app:take_events()
			t.equal(#gamma_events, 1)
			t.equal(gamma_events[1].PluginAct.plugin, "heiko-agents")
			t.equal(gamma_events[1].PluginAct.action, { act = "for", agent = fixtures.actor("gamma"), operation = { dismiss = note } })
			local gamma_req = gamma_events[1].PluginAct.request
			assert(type(gamma_req) == "string" and #gamma_req > 0, "expected request id for gamma dismiss")

			-- 3. Type into beta's free-text input, submit, then reject -> draft & error retained.
			app:click("agent-answer/" .. fixtures.actor("beta") .. "/" .. question)
			app:type("Hold until canary passes")
			app:take_events()
			local answer_btn = find_notice_button(app, "beta", "Answer", min_x)
			assert(answer_btn ~= nil, "expected Answer button for beta")
			app:assert_hittable(answer_btn.id)
			app:click(answer_btn.id)
			local beta_events = app:take_events()
			t.equal(#beta_events, 1)
			t.equal(beta_events[1].PluginAct.plugin, "heiko-agents")
			t.equal(beta_events[1].PluginAct.action, { act = "for", agent = fixtures.actor("beta"), operation = { answer = { notice = question,
				answer = "Hold until canary passes" } } })
			local beta_req = beta_events[1].PluginAct.request

			app:host_update({
				PluginActionFinished = {
					plugin = "heiko-agents",
					request = beta_req,
					error = "Agent rejected answer",
				},
			})
			t.equal(has_text(app, "Agent rejected answer", min_x), true)

			-- 4. Complete alpha & gamma (plus duplicate completion) and publish converged catalog.
			app:host_update({
				PluginActionFinished = {
					plugin = "heiko-agents",
					request = alpha_req,
				},
			})
			app:host_update({
				PluginActionFinished = {
					plugin = "heiko-agents",
					request = alpha_req,
				},
			})
			app:host_update({
				PluginActionFinished = {
					plugin = "heiko-agents",
					request = gamma_req,
				},
			})
			publish(app, {
				agent_entry("alpha", empty),
				agent_entry("beta", {
					notice_entry(question, 1700000002, "Deploy to production now?", empty),
				}),
				agent_entry("gamma", empty),
			})
			app:assert_layout_clean()
			t.equal(has_text(app, "Nightly build completed.", min_x), false)
			t.equal(has_text(app, "Deploy to production now?", min_x), true)
			t.equal(has_text(app, "Agent rejected answer", min_x), true)

			-- Retry beta's retained draft without retyping.
			local retry_btn = find_notice_button(app, "beta", "Answer", min_x)
			assert(retry_btn ~= nil, "expected Answer button with retained draft after rejection")
			app:click(retry_btn.id)
			local retry_events = app:take_events()
			t.equal(#retry_events, 1)
			t.equal(retry_events[1].PluginAct.action.operation.answer.answer, "Hold until canary passes")
		end
	)
end

t.screen("client_agents_notices preserves draft across notice reordering without cross-notice dispatch", function(app)
	app:desktop()
	app:open("client-home")
	app:open("agents")
	publish(app, {
		agent_entry("alpha", {
			notice_entry(shared, 1700000001, "Ship release?", empty),
		}),
		agent_entry("beta", {
			notice_entry(shared, 1700000002, "Ship release?", empty),
		}),
	})
	app:take_events()
	require_client_root(app)

	-- Edit beta's draft while beta is second.
	app:click("agent-answer/" .. fixtures.actor("beta") .. "/" .. shared)
	app:type("Beta draft")
	app:take_events()

	-- Reorder catalog so beta is first and alpha is second.
	publish(app, {
		agent_entry("beta", {
			notice_entry(shared, 1700000002, "Ship release?", empty),
		}),
		agent_entry("alpha", {
			notice_entry(shared, 1700000001, "Ship release?", empty),
		}),
	})
	app:assert_layout_clean()

	-- Submitting beta's answer targets (beta, q-shared), never alpha.
	local beta_btn = find_notice_button(app, "beta", "Answer", 244)
	assert(beta_btn ~= nil, "expected Answer button for beta after reorder")
	app:click(beta_btn.id)
	local events = app:take_events()
	t.equal(#events, 1)
	t.equal(events[1].PluginAct.plugin, "heiko-agents")
	t.equal(events[1].PluginAct.action, { act = "for", agent = fixtures.actor("beta"), operation = { answer = { notice = shared,
		answer = "Beta draft" } } })
end)

t.screen("client_agents_notices opens a named inbox from a desktop notification without a chat", function(app)
	app:desktop()
	app:open("page:heiko-agents/agents?agent=" .. fixtures.actor("beta"))
	local alpha = agent_entry("alpha", { notice_entry(timer, 300, "First private reminder") })
	local beta = agent_entry("beta", { notice_entry(timer, 300, "Second private reminder") })
	alpha.chat = nil
	beta.chat = nil
	publish(app, { alpha, beta })
	require_client_root(app)
	t.equal(has_text(app, "Second private reminder"), true)
	t.equal(has_text(app, "First private reminder"), false)
	beta.name = "renamed"
	publish(app, { beta, alpha })
	t.equal(has_text(app, "Second private reminder"), true)
	t.equal(has_text(app, "First private reminder"), false)
	app:assert_layout_clean()
end)

-- A report of an agent is longer than any window is wide.
t.screen("a note of any length wraps, with its button beside it", function(app)
	app:open("agents")
	for _, width in ipairs({ 900, 1440, 1920 }) do
		app:resize(width, 900)
		for _, words in ipairs({ 1, 20, 60, 150 }) do
			local said = string.rep("finding ", words - 1) .. "end"
			publish(app, { agent_entry("alpha", { notice_entry(note, 300, said, nil) }) })
			app:assert_layout_clean()
			local text, title, button
			for _, el in ipairs(app:elements()) do
				if el.x >= 244 then
					if el.text == said then text = text or el end
					if el.text == "Agents" then title = title or el end
					if el.kind == "button" and el.text == "Dismiss" then button = el end
				end
			end
			local case = string.format("%d words at %d", words, width)
			t.equal(math.abs(text.x - title.x) <= 4, true, case .. ": the note starts where the title does")
			t.equal(text.x + text.w <= button.x, true, case .. ": the note ends before its button")
			t.equal(button.x + button.w <= width, true, case .. ": the button is in the window")
		end
	end
end)

-- Above any other page of the agent, there is the chat beside it too.
t.screen("a note or a request above a page stays inside it", function(app)
	local said
	local kinds = {
		note = function(words)
			said = string.rep("finding ", words - 1) .. "end"
			return notice_entry(note, 300, said, nil)
		end,
		question = function(words)
			said = string.rep("finding ", words - 1) .. "end?"
			return notice_entry(question, 300, said, { "Yes", "Not now" })
		end,
		repository = function()
			said = "Access lasts until you turn it off in Agent settings. GitHub permissions stay the same."
			return {
				id = shared, at = 300, kind = "repository", text = "Fix login",
				request = { repo = "acme/site", listing = { kind = "unlisted" }, via = json.null },
			}
		end,
	}
	local last = { note = "Dismiss", question = "Not now", repository = "Decline" }
	app:desktop()
	app:open("issues")
	for _, width in ipairs({ 900, 1440, 1920 }) do
		app:resize(width, 900)
		for _, kind in ipairs({ "note", "question", "repository" }) do
			local make = kinds[kind]
			for _, words in ipairs(if kind == "repository" then { 1 } else { 1, 20, 60, 150 }) do
				local entry = make(words)
				app:host_update(fixtures.catalog({
					owners = fixtures.owners({ { id = "agent-" .. fixtures.actor("alpha"), name = "alpha" } }),
					plugin_data = { ["heiko-agents"] = { agents = { agent_entry("alpha", { entry }) } } },
				}))
				app:assert_layout_clean()
				local text, button
				for _, el in ipairs(app:elements()) do
					if el.text == said then text = text or el end
					if el.kind == "button" and el.text == last[kind] then button = el end
				end
				local case = string.format("%s of %d words at %d", kind, words, width)
				t.equal(text ~= nil and button ~= nil, true, case .. ": it shows")
				local clear = text.x + text.w <= button.x or text.y + text.h <= button.y
				t.equal(clear, true, case .. ": the words end before the button")
				-- 60 words are wider than any of these windows. On one line
				-- their end would be cut off.
				t.equal(words < 60 or text.h >= 30, true, case .. ": the words wrap")
				t.equal(text.x + text.w <= width and button.x + button.w <= width, true, case .. ": it is in the window")
			end
		end
	end
end)
