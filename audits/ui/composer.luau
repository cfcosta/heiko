-- Desired behavior for open findings. Keep outside the gating suite until fixed.
local t = require("heiko").test

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function draft(app)
	for _, el in ipairs(app:elements()) do
		if el.id == "composer-input" then return el.text end
	end
	error("missing composer")
end

local function submit(app)
	click(app, "composer-submit")
	for _, event in ipairs(app:take_events()) do
		if event.NewRun then return event.NewRun end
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
	local inbox = mode == "phone" and "tab-inbox" or "nav-inbox"
	local new = mode == "phone" and "phone-new-run-btn" or "nav-new-run"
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
			if event.Say then error("redirected " .. event.Say.text .. " to " .. event.Say.run) end
			if event.NewRun then table.insert(launches, event.NewRun) end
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

	t.screen("#146 cancelling Slash commands keeps the draft on " .. mode, function(app)
		start(app, "keep me")
		click(app, "composer-slash-btn")
		app:assert_visible("slash-popover")
		app:key("escape")
		click(app, inbox)
		click(app, new)
		t.equal(draft(app), "keep me")
	end)

	for _, cmd in ipairs({ "clear", "models" }) do
		t.screen("#147 consuming /" .. cmd .. " clears the draft on " .. mode, function(app)
			start(app, "/")
			click(app, "slash-" .. cmd)
			if cmd == "clear" then
				t.equal(draft(app), "")
				click(app, inbox)
			else
				app:assert_route("Models")
			end
			click(app, new)
			t.equal(draft(app), "")
		end)
	end
end
