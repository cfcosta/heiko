-- GPUI UI property tests for heiko-ask's waiting question panel.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local function gen_option(draw, idx)
	local labels = {
		"Keep it simple",
		"Hold open (Recommended)",
		"Stream incrementally",
		"Retry with exponential backoff",
	}
	local label = draw(g.sampled_from(labels)) .. " #" .. tostring(idx)
	local desc = draw(g.sampled_from({
		"Short note.",
		"Blocks the tool call until the person answers.",
		"Applies across all active chats in this repository.",
	}))
	return { label = label, description = desc }
end

local function gen_questions(draw)
	local count = draw(g.integers({ min = 1, max = 3 }))
	local list = {}
	for i = 1, count do
		local opt_count = draw(g.integers({ min = 2, max = 4 }))
		local opts = {}
		for j = 1, opt_count do
			table.insert(opts, gen_option(draw, j))
		end
		table.insert(list, {
			question = "Question " .. tostring(i) .. ": how should this behave?",
			header = "Step " .. tostring(i),
			multi_select = draw(g.booleans()),
			options = opts,
		})
	end
	return { questions = list }
end

t.screen_property("ask panel lays out cleanly and Decline emits an action across widths", function(draw, app)
	local run = t.run({ id = "r1" })
	run:begin_tool("ask", gen_questions(draw), "call_1")
	local view = run:view()
	t.equal(view.composer ~= nil, true, "waiting ask renders a composer panel")

	local width = draw(g.integers({ min = 360, max = 1440 }))
	app:resize(width, 900)
	app:render_tree(view.composer)
	app:assert_layout_clean()
	app:assert_visible("Decline")

	app:take_tree_actions()
	app:click("Decline")
	local actions = app:take_tree_actions()
	t.equal(#actions, 1, "clicking Decline emits one tree action")
	t.equal(actions[1].action, "luau/plugin/decline", "Decline emits the decline action")
end, { cases = 15 })
