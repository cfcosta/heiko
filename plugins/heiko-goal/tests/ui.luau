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

