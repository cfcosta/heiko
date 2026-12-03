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
		name = "heiko",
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
		app:assert_visible("Add a rule")
		app:take_tree_actions()
		app:click("Add a rule")
		local actions = app:take_tree_actions()
		t.equal(#actions, 1, "clicking Add a rule emits one tree action")
		t.equal(actions[1].action, "luau/plugin/open", "Add a rule emits the open action")
	end
end, { cases = 20 })

-- The board's page (`constitution.html`): six rules, three of them
-- caught, on a desktop and a phone.
t.screen("the board's page lays out cleanly on the desktop and a phone", function(app)
	local function rule(id, on, review, block)
		return { id = id, text = "The rule " .. id .. " says what it holds.", on = on, review = review, block = block }
	end
	local tree = page.tree({
		name = "heiko-agent",
		decide = true,
		constitution = {
			rules = {
				rule("R1", { "exec_command.cmd" }, 0.3, 0.6),
				rule("R2", { "edit.newText", "write.content" }, 0.3, 0.8),
				rule("R3", { "edit.newText", "write.content" }, 0.4, 0.85),
				rule("R6", { "final answer" }, 0.4, 0.75),
			},
			max_holds = 3,
			on_error = "allow",
		},
		totals = {
			runs = 1,
			checked = 5,
			flagged = 1,
			blocked = 1,
			failed = 0,
			per_rule = { R1 = { 0, 1, 0 }, R2 = { 1, 0, 0 }, R6 = { 0, 0, 1 } },
		},
		waiting = {},
		handled = {},
		caught = {
			R1 = "rm -rf target/debug/incremental",
			R2 = "let secs: u64 = header.to_str().unwrap().parse().unwrap();",
			R6 = "Make the HTTP client honor retry-after on 429s",
		},
	})
	for _, size in ipairs({ "desktop", "phone" }) do
		app[size](app)
		app:render_tree(tree)
		app:assert_layout_clean()
		app:assert_visible("Settings")
	end
end)
