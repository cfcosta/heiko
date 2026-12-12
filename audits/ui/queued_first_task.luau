local t = require("heiko").test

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
			app:host_update({ Setup = { Clone = { name = "cfcosta/" .. id, state = "Ready", id = id } } })
		end
		for _, event in ipairs(app:take_events()) do
			if event.NewRun then error("launched deleted task " .. event.NewRun.prompt) end
		end
	end)
end
