-- heiko-goal on the screen: a goal's states, in the demo's run, at a
-- desktop's size and a phone's, and the inbox's stopped run whose
-- checks are rows under the goal's icon (`inbox-stopped`).
local heiko = require("heiko")
local t = heiko.test

local SIZES = { "desktop", "phone" }

t.screen("a goal's states lay out cleanly on the desktop and a phone", function(app)
	for _, size in ipairs(SIZES) do
		for _, screen in ipairs({ "goal", "goal-met", "goal-stopped", "inbox-stopped" }) do
			app:open(screen)
			app[size](app)
			app:assert_layout_clean()
		end
	end
end)

t.screen("Plugins screen shows individual Luau plugins and toggles them cleanly on desktop and phone", function(app)
	for _, size in ipairs(SIZES) do
		app:open("plugins")
		app[size](app)
		app:assert_layout_clean()
		app:assert_present("plugin-heiko-goal")
		app:assert_present("plugin-toggle-heiko-goal")
		app:assert_present("plugin-heiko-memory")
		app:assert_present("plugin-toggle-heiko-memory")
	end

	app:open("plugins")
	app:resize(1440, 2400)
	app:take_events()
	app:click("plugin-toggle-heiko-goal")
	local events = app:take_events()
	local toggled = false
	for _, ev in ipairs(events) do
		local act = ev.PluginAct
		if act and act.plugin == "heiko-luau-plugins" and act.action then
			if
				act.action.act == "set_enabled"
				and act.action.plugin == "heiko-goal"
				and act.action.enabled == false
			then
				toggled = true
			end
		end
	end
	t.equal(toggled, true, "clicking plugin-toggle-heiko-goal should dispatch set_enabled=false to heiko-luau-plugins")
	app:assert_layout_clean()
end)

