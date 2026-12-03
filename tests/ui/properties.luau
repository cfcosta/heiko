-- Property-based UI tests driven by Hegel (`t.screen_property`).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

-- 1. Responsive width fuzzing: arbitrary desktop, split-pane, and phone
-- viewports across every demo screen must never panic or overflow.
t.screen_property("every demo screen lays out cleanly across arbitrary widths", function(draw, app)
	local screens = app.screens()
	local screen = draw(g.sampled_from(screens))
	local width = draw(g.integers({ min = 360, max = 1920 }))
	local height = draw(g.integers({ min = 600, max = 1200 }))

	app:resize(width, height)
	app:open(screen)
	app:assert_layout_clean()

	-- Resizing across the phone/desktop breakpoint and back keeps layout clean.
	local other_width = width <= 500 and 1440 or 390
	app:resize(other_width, height)
	app:assert_layout_clean()
end, { cases = 25 })

-- 2. Shrinking chaos monkey: random sequences of clicks on visible controls,
-- Escape keys, and viewport resizes must never panic or break layout.
t.screen_property("random click walks never panic or break layout", function(draw, app)
	local screens = app.screens()
	local start = draw(g.sampled_from(screens))
	local start_phone = draw(g.booleans())
	local width = start_phone and 390 or 1440
	local height = start_phone and 844 or 900

	app:resize(width, height)
	app:open(start)
	app:assert_layout_clean()

	local steps = draw(g.integers({ min = 1, max = 6 }))
	for _ = 1, steps do
		local action = draw(g.sampled_from({ "click", "click", "click", "escape", "resize" }))
		if action == "escape" then
			app:key("escape")
		elseif action == "resize" then
			width = width <= 500 and 1440 or 390
			height = width <= 500 and 844 or 900
			app:resize(width, height)
		else
			-- Only click interactive controls currently inside the viewport.
			local clickable = {}
			for _, el in ipairs(app:elements()) do
				if
					(el.kind == "button" or el.kind == "link" or el.kind == "segment")
					and el.w > 0
					and el.h > 0
					and el.x >= 0
					and el.y >= 0
					and el.x + el.w <= width
					and el.y + el.h <= height
				then
					table.insert(clickable, el)
				end
			end
			if #clickable > 0 then
				local idx = draw(g.integers({ min = 1, max = #clickable }))
				local target = clickable[idx]
				app:click_xy(target.x + target.w / 2, target.y + target.h / 2)
			end
		end
		app:assert_layout_clean()
	end
end, { cases = 20 })

-- A walk found it: "open folder" on the skills page asked the platform to
-- reveal a path, which a headless one cannot, and heiko panicked. A
-- folder opens by its link now.
t.screen("opening a skill's folder opens it by its link", function(app)
	app:resize(1440, 900)
	app:open("skills")
	app:click("open folder")
	app:assert_layout_clean()
end)
