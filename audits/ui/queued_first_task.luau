local t = require("heiko").test

local function ready(app, id)
	app:host_update({ Setup = { Clone = { name = "cfcosta/" .. id, state = "Ready", id = id } } })
end

local function launches(app)
	local result = {}
	for _, event in ipairs(app:take_events()) do
		if event.NewRun then table.insert(result, event.NewRun) end
	end
	return result
end

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen("#159 editing a queued first task on " .. mode, function(app)
		app[mode](app)
		app:open("ready")
		app:click("setup-first-task")
		app:type("draft")
		app:click("first-run")
		app:assert_visible("first-run-waiting")
		app:click("setup-first-task")
		for _ = 1, 5 do app:key("backspace") end
		app:assert_visible("setup-first-task")
		for _, el in ipairs(app:elements()) do
			if el.id == "setup-first-task" then t.equal(el.text, "") end
		end
		app:take_events()
		for _, id in ipairs({ "heiko-agent", "docbert" }) do
			ready(app, id)
		end
		for _, event in ipairs(app:take_events()) do
			if event.NewRun then error("launched deleted task " .. event.NewRun.prompt) end
		end
	end)

	t.screen("#159 only a second Start commits the updated task on " .. mode, function(app)
		app[mode](app)
		app:open("ready")
		app:host_update({ Setup = { Clone = {
			name = "cfcosta/heiko-agent", state = { Cloning = { share = 0, detail = "starting" } },
		} } })
		app:click("setup-first-task")
		app:type("draft")
		app:click("first-run")
		app:assert_visible("first-run-waiting")
		app:click("setup-first-task")
		app:type(" revised")
		local revised
		for _, el in ipairs(app:elements()) do
			if el.id == "setup-first-task" then revised = el.text end
		end
		t.equal(revised ~= "draft", true)
		t.equal(pcall(function() app:assert_present("first-run-waiting") end), false)

		ready(app, "docbert")
		t.equal(#launches(app), 0)
		app:click("setup-first-task")
		app:key("enter")
		app:assert_visible("first-run-waiting")
		ready(app, "heiko-agent")
		local started = launches(app)
		t.equal(#started, 1)
		t.equal(started[1].prompt, revised)
		t.equal(started[1].project, "heiko-agent")
		ready(app, "heiko-agent")
		t.equal(#launches(app), 0)
	end)
end
