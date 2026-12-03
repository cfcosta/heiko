-- GPUI UI property tests for heiko-constitution's rules & review page.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local page = require("page")

local function gen_rule(draw, i)
	local texts = {
		"Never push force-rewritten history to main.",
		"Keep every SQL migration idempotent and reversible.",
		"Run the release test suite before committing changes.",
	}
	local places = draw(g.sampled_from({
		{ "exec_command" },
		{ "edit", "write" },
		{ "exec_command", "edit", "write" },
	}))
	return {
		id = "rule-" .. tostring(i),
		name = "Rule " .. tostring(i),
		rule = draw(g.sampled_from(texts)),
		on = places,
		block = 0.85,
		review = 0.5,
		holds = draw(g.integers({ min = 0, max = 5 })),
	}
end

t.screen_property("constitution page lays out cleanly for arbitrary rule sets and widths", function(draw, app)
	local count = draw(g.integers({ min = 0, max = 8 }))
	local list = {}
	for i = 1, count do
		table.insert(list, gen_rule(draw, i))
	end
	local tree = page.tree({
		repo = "heiko",
		decide = draw(g.booleans()),
		constitution = {
			rules = list,
			max_holds = draw(g.integers({ min = 0, max = page.MAX_HOLDS })),
			on_error = draw(g.sampled_from({ "allow", "block" })),
			enabled = true,
		},
		totals = {
			runs = draw(g.integers({ min = 0, max = 25 })),
			checked = draw(g.integers({ min = 0, max = 500 })),
			flagged = draw(g.integers({ min = 0, max = 50 })),
			blocked = draw(g.integers({ min = 0, max = 20 })),
			failed = draw(g.integers({ min = 0, max = 5 })),
			per_rule = {},
		},
		waiting = {},
		handled = {},
		caught = {},
	})

	local width = draw(g.integers({ min = 360, max = 1440 }))
	app:resize(width, 900)
	app:render_tree(tree)
	app:assert_layout_clean()

	if count > 0 then
		app:assert_visible("add a rule")
		app:take_tree_actions()
		app:click("add a rule")
		local actions = app:take_tree_actions()
		t.equal(#actions, 1, "clicking add a rule emits one tree action")
		t.equal(actions[1].action, "luau/plugin/open", "add a rule emits the open action")
	end
end, { cases = 20 })
