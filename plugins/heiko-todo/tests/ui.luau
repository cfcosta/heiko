-- GPUI UI property tests for heiko-todo's checklist band above the composer.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local function gen_steps(draw)
	local count = draw(g.integers({ min = 1, max = 15 }))
	local texts = {
		"Read the handler",
		"Update the wire codec and round-trip tests",
		"Verify desktop and phone layout bounds",
		"Run release nextest suite",
	}
	local steps = {}
	local has_in_progress = false
	for i = 1, count do
		local status = draw(g.sampled_from({ "done", "pending", "in_progress" }))
		if status == "in_progress" then
			if has_in_progress then
				status = "pending"
			else
				has_in_progress = true
			end
		end
		table.insert(steps, {
			text = draw(g.sampled_from(texts)) .. " (" .. tostring(i) .. ")",
			status = status,
		})
	end
	return steps
end

t.screen_property("todo band lays out cleanly for any valid step list and width", function(draw, app)
	local run = t.run({})
	run:tool("todo_write", { steps = gen_steps(draw) })
	local view = run:view()
	t.equal(view.band ~= nil, true, "non-empty todo list renders a band")

	local width = draw(g.integers({ min = 360, max = 1440 }))
	app:resize(width, 900)
	app:render_tree(view.band)
	app:assert_layout_clean()
end, { cases = 20 })
