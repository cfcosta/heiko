-- A command a run left running in the background ends in the row of the
-- `exec_command` call that started it (ADR 0038, ADR 0093: the
-- mark says the state, the words say the data). The demo screen `background-commands` has three
-- such rows: process 3 ended with 0 after 12 s, process 5 with 1 after
-- 2 m 05 s, and process 7 still runs.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local rows_hold = require("transcript").background_rows_hold

t.screen("a background command ends in its own row, on a desktop and a phone", function(app)
	for _, viewport in ipairs({ { 1440, 900 }, { 390, 844 } }) do
		app:resize(viewport[1], viewport[2])
		app:open("background-commands")
		rows_hold(app, viewport[1])
	end
end)

t.screen_property("a background command's row holds at any width", function(draw, app)
	local width = draw(g.integers({ min = 360, max = 1920 }))
	local height = draw(g.integers({ min = 700, max = 1200 }))
	app:resize(width, height)
	app:open("background-commands")
	rows_hold(app, width)
end, { cases = 20 })
