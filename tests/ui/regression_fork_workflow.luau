-- Isolate the fork path from the New Run launch state machine.
local t = require("heiko").test
local ui = require("ui")

local click = ui.click

local function find_fork_button(app)
	return ui.find_element(app, function(el)
		return el.kind == "button" and string.sub(el.text, 1, 15) == "Fork from turn "
	end)
end

local function click_fork(app)
	local btn = assert(find_fork_button(app), "missing Fork button")
	click(app, btn.id)
	return btn
end

local function end_turn(app, run_id, turn)
	app:run_event({
		TurnEnd = {
			run = run_id,
			turn = turn,
			usage = {
				input = 0,
				output = 0,
				cacheRead = 0,
				cacheWrite = 0,
				totalTokens = 0,
				cost = { input = 0, output = 0, cacheRead = 0, cacheWrite = 0, total = 0 },
			},
		},
	})
end

local function start(app)
	app:desktop()
	app:open("run")
	end_turn(app, "retry-after", 1)
	app:take_events()
	click(app, "composer-input")
	app:type("inspect index")
	click_fork(app)
	local requests = ui.events(app, "Fork")
	t.equal(#requests, 1)
	local x = requests[1]
	t.equal(x.prompt, "inspect index")
	t.equal(x.run, "retry-after")
	return x
end

local function answer(app, x)
	app:seed_run({
		id = "newfork", title = "child", forked_from = "retry-after",
		request = x.request, project = "heiko-agent", prompt = x.prompt,
	})
end

t.screen("#149 untouched Fork follows the child", function(app)
	answer(app, start(app))
	app:assert_route('Run(RunId("newfork"))')
end)

t.screen("#149 pending Fork keeps typing on the parent", function(app)
	local x = start(app)
	click(app, "composer-input")
	app:type("stay")
	answer(app, x)
	app:take_events()
	app:type(" here")
	app:key("enter")
	local messages = ui.events(app, "Say")
	t.equal(#messages, 1)
	t.equal(messages[1].run, "retry-after")
	t.equal(messages[1].text, "stay here")
end)

t.screen("#150 failed Fork retains the prompt for recovery", function(app)
	local x = start(app)
	click(app, "composer-input")
	app:type("newer draft")
	ui.click_button(app, "Search")
	app:type("history")
	app:key("enter")
	app:assert_route("History")
	app:host_update({ LaunchFailed = { request = x.request, error = "offline" } })
	t.equal(ui.has_text(app, "Could not fork the run"), false)
	app:open("run")
	app:assert_text("inspect index")
	app:assert_text("newer draft")
	ui.click_button(app, "Edit draft")
	t.equal(ui.has_text(app, "Could not fork the run"), false)
	app:take_events()
	click(app, "composer-submit")
	for _, event in ipairs(app:take_events()) do
		if event.Say then
			t.equal(event.Say.text, "newer draft\n\ninspect index")
			return
		end
	end
	error("missing recovered parent message")
end)

t.screen("#150 retry resends the original intent and leaves newer input alone", function(app)
	local x = start(app)
	click(app, "composer-input")
	app:type("newer draft")
	app:host_update({ LaunchFailed = { request = x.request, error = "offline" } })
	app:take_events()
	ui.click_button(app, "Retry")
	local events = app:take_events()
	t.equal(#events, 1)
	local retry = events[1].Fork
	t.equal(retry.request == x.request, false)
	x.request = retry.request
	t.equal(retry, x)
	answer(app, retry)
	app:assert_route('Run(RunId("retry-after"))')
	app:assert_text("newer draft")
	t.equal(ui.has_text(app, "Could not fork the run"), false)
end)

t.screen("#151 a repeated Fork cannot replace the first request", function(app)
	local x = start(app)
	local btn = find_fork_button(app)
	if btn and pcall(function() app:assert_hittable(btn.id) end) then
		app:click(btn.id)
	end
	for _, e in ipairs(app:take_events()) do
		if e.Fork then error("duplicate fork with prompt [" .. e.Fork.prompt .. "]") end
	end
	answer(app, x)
	app:assert_route('Run(RunId("newfork"))')
end)

t.screen_machine("#151 empty and nonempty Fork requests stay single across repeated activation", {
	init = function(draw, app)
		app:desktop()
		app:open("run")
		end_turn(app, "retry-after", 1)
		local prompt = draw(t.gen.sampled_from({ "", "inspect index" }))
		if prompt ~= "" then
			click(app, "composer-input")
			app:type(prompt)
		end
		app:take_events()
		click_fork(app)
		local request
		for _, event in ipairs(app:take_events()) do
			if event.Fork then
				t.equal(request, nil)
				request = event.Fork
			end
		end
		t.equal(request.prompt, prompt)
		return { app = app, request = request, phase = "pending" }
	end,
	steps = 8,
	rules = {
		repeat_click = function(m)
			t.assume(m.phase == "pending")
			t.equal(find_fork_button(m.app), nil)
			m.app:assert_text("Forking")
			t.equal(#m.app:take_events(), 0)
		end,
		resize = function(m, draw)
			m.app:resize(draw(t.gen.sampled_from({ 1140, 1440 })), 900)
		end,
		peer = function(m)
			t.assume(m.phase == "pending")
			m.app:seed_run({
				id = "peer-fork", title = "peer", forked_from = m.request.run,
				request = "peer-request", project = "heiko-agent", prompt = m.request.prompt,
			})
			m.app:assert_route('Run(RunId("retry-after"))')
		end,
		fail = function(m)
			t.assume(m.phase == "pending")
			m.app:host_update({ LaunchFailed = { request = m.request.request, error = "offline" } })
			m.app:assert_text("offline")
			m.phase = "failed"
		end,
		retry = function(m)
			t.assume(m.phase == "failed")
			ui.click_button(m.app, "Retry")
			local events = m.app:take_events()
			t.equal(#events, 1)
			local request = events[1].Fork
			t.equal(request.prompt, m.request.prompt)
			t.equal(request.request == m.request.request, false)
			m.request = request
			m.phase = "pending"
		end,
		succeed = function(m)
			t.assume(m.phase == "pending")
			answer(m.app, m.request)
			m.app:assert_route('Run(RunId("newfork"))')
			m.phase = "done"
		end,
	},
})
