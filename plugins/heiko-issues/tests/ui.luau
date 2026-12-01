-- GPUI UI property tests for heiko-issues's board, list, and graph views.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

t.screen_property("issues page lays out cleanly across board/list/graph views and widths", function(draw, app)
	local run = t.run({})
	local count = draw(g.integers({ min = 0, max = 8 }))
	local titles = {
		"Fix retry backoff on 429",
		"Add phone layout sweep",
		"Support custom XDG directories",
		"Compact outbox intervals eagerly",
	}
	for i = 1, count do
		run:tool("issue_create", {
			title = draw(g.sampled_from(titles)) .. " #" .. tostring(i),
			priority = draw(g.integers({ min = 0, max = 4 })),
			kind = draw(g.sampled_from({ "bug", "feature", "task" })),
		})
	end

	local view_mode = draw(g.sampled_from({ "board", "list", "graph" }))
	local tree = run:page("board", { view = view_mode })
	local width = draw(g.integers({ min = 360, max = 1440 }))
	app:resize(width, 900)
	app:render_tree(tree)
	app:assert_layout_clean()
end, { cases = 20 })
