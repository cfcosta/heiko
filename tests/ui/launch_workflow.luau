-- One model for deterministic transition coverage and longer Hegel walks.
-- Only transitions in this table may emit a NewRun (submit and retry).
local t = require("heiko").test
local g = t.gen
local edges = {
	draft = { submit = "pending" },
	pending = { fail = "failed", repeatClick = "pending", leave = "away", answer = "opened", peer = "pending" },
	failed = { retry = "pending", dismiss = "draft" },
	away = { answer = "finishedAway", peer = "away" },
	opened = { compose = "draft" },
	finishedAway = { compose = "draft" },
}

local function start(app, phone)
	if phone then app:phone() else app:desktop() end
	app:open("new-run")
	app:take_events()
	return { app = app, phone = phone, state = "draft", serial = 0, seen = {} }
end

local function launchStates(app)
	local states = {}
	for _, el in ipairs(app:elements()) do
		local request = string.match(el.id, "^launch%-state%-(.+)$")
		if request then states[request] = el.text end
	end
	return states
end

local function check(m)
	local app = m.app
	app:assert_layout_clean()
	if m.state == "opened" then
		app:assert_route('Run(RunId("' .. m.run .. '"))')
	elseif m.state == "away" or m.state == "finishedAway" then
		app:assert_route("Inbox { done: false, item: None }")
	else
		app:assert_route("NewRun")
		if m.state == "pending" then
			t.equal(launchStates(app), { [m.ask.request] = "Starting…" })
			app:assert_visible("launch-state-" .. m.ask.request)
		elseif m.state == "failed" then
			t.equal(launchStates(app), { [m.ask.request] = "Not started" })
			app:assert_text("offline")
			app:assert_hittable("launch-retry-" .. m.ask.request)
		else
			t.equal(launchStates(app), {})
			app:assert_hittable("composer-input")
		end
	end
end

local function step(m, action)
	local app = m.app
	local function click(id)
		app:assert_hittable(id)
		app:click(id)
	end
	m.serial += 1
	local prompt = "Audit " .. m.serial
	if action == "submit" then
		click("composer-input")
		app:type(prompt)
		click("composer-submit")
	elseif action == "repeatClick" then
		click("composer-submit")
	elseif action == "fail" then
		app:host_update({ LaunchFailed = { request = m.ask.request, error = "offline" } })
	elseif action == "retry" or action == "dismiss" then
		click("launch-" .. action .. "-" .. m.ask.request)
	elseif action == "leave" then
		click(m.phone and "tab-inbox" or "nav-inbox")
	elseif action == "compose" then
		click(m.phone and "phone-new-run-btn" or "nav-new-run")
	elseif action == "answer" or action == "peer" then
		local id = action .. m.serial
		if action == "answer" then m.run = id end
		-- Same prompt and project. Only the request distinguishes our reply.
		app:seed_run({
			id = id, title = id, project = "heiko-agent", model = m.ask.model.model,
			prompt = m.ask.prompt, request = action == "answer" and m.ask.request or nil,
		})
	else
		error("missing driver for " .. action)
	end

	local starts = {}
	for _, event in ipairs(app:take_events()) do
		if type(event) == "table" and event.NewRun then table.insert(starts, event.NewRun) end
	end
	if action == "submit" then
		t.equal(#starts, 1)
		m.ask = starts[1]
		t.equal(m.ask.prompt, prompt)
		t.equal(m.ask.project, "heiko-agent")
		t.equal(type(m.ask.request), "string")
		t.equal(m.ask.request ~= "" and not m.seen[m.ask.request], true, "fresh launch ID")
		m.seen[m.ask.request] = true
	elseif action == "retry" then
		t.equal(starts, { m.ask }, "retry the same request and payload")
	else
		t.equal(#starts, 0, action .. " must not launch")
	end
	m.state = assert(edges[m.state][action])
end

-- Replay the shortest prefix to each state, then drive each outgoing
-- transition once. Never deduplicate on route alone (three states share NewRun).
for _, phone in ipairs({ false, true }) do
	t.screen((phone and "phone" or "desktop") .. " launch workflow covers every transition", function(app)
		local queue = { "draft" }
		local paths = { draft = {} }
		local count = 0
		local i = 1
		while i <= #queue do
			local from = queue[i]
			i += 1
			local actions = {}
			for action in pairs(edges[from]) do table.insert(actions, action) end
			table.sort(actions)
			for _, action in ipairs(actions) do
				local path = table.clone(paths[from])
				table.insert(path, action)
				local ok, err = pcall(function()
					app:reset()
					local m = start(app, phone)
					check(m)
					for _, name in ipairs(path) do
						step(m, name)
						check(m)
					end
				end)
				if not ok then error(table.concat(path, " -> ") .. ": " .. tostring(err)) end
				count += 1
				local to = edges[from][action]
				if not paths[to] then
					paths[to] = path
					table.insert(queue, to)
				end
			end
		end
		t.equal(#queue, 6, "reachable launch states")
		t.equal(count, 12, "covered launch transitions")
	end)
end

local rules = {
	resize = function(m)
		m.phone = not m.phone
		if m.phone then m.app:phone() else m.app:desktop() end
	end,
}
for _, outgoing in pairs(edges) do
	for action in pairs(outgoing) do
		rules[action] = function(m)
			t.assume(edges[m.state][action] ~= nil)
			step(m, action)
		end
	end
end

t.screen_machine("launch workflow preserves intent across retries, late replies and resize", {
	init = function(draw, app)
		return start(app, draw(g.booleans()))
	end,
	steps = 12,
	rules = rules,
	invariant = check,
}, { cases = 12 })

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function submit(app)
	click(app, "composer-submit")
	for _, event in ipairs(app:take_events()) do
		if type(event) == "table" and event.NewRun then return event.NewRun end
	end
	error("missing NewRun")
end

local function answer(app, ask)
	app:seed_run({
		id = "reply-" .. ask.prompt, title = ask.prompt, project = "heiko-agent",
		model = ask.model.model, prompt = ask.prompt, request = ask.request,
	})
end

for _, mode in ipairs({ "desktop", "phone" }) do
	local function start(app, text)
		app[mode](app)
		app:open("new-run")
		app:take_events()
		click(app, "composer-input")
		app:type(text)
	end

	t.screen("#145 late answer cannot redirect typing on " .. mode, function(app)
		start(app, "A")
		local a = submit(app)
		click(app, "composer-input")
		app:type("B")
		answer(app, a)
		app:take_events()
		app:type("C")
		app:key("enter")
		local launches = {}
		for _, event in ipairs(app:take_events()) do
			if type(event) == "table" and event.Say then error("redirected " .. event.Say.text .. " to " .. event.Say.run) end
			if type(event) == "table" and event.NewRun then table.insert(launches, event.NewRun) end
		end
		t.equal(#launches, 1)
		t.equal(launches[1].prompt, "BC")
		t.equal(launches[1].project, "heiko-agent")
		t.equal(launches[1].request == a.request, false)
	end)

	for _, order in ipairs({ "AB", "BA" }) do
		t.screen("#145 latest launch wins in order " .. order .. " on " .. mode, function(app)
			start(app, "A")
			local a = submit(app)
			click(app, "composer-input")
			app:type("B")
			local b = submit(app)
			answer(app, order == "AB" and a or b)
			answer(app, order == "AB" and b or a)
			app:assert_route('Run(RunId("reply-B"))')
		end)
	end

end
