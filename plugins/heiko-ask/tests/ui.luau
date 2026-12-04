-- heiko-ask on the screen: the ask under its call's row, at a desktop's
-- size and a phone's (the boards `inbox-ask` and `phone-ask`): one
-- question, several, a checklist and a note, drawn alone and in the
-- demo's screens; and its buttons carry out the plugin's actions.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local SIZES = { "desktop", "phone" }

-- One question, as the boards ask it.
local function lone(multi)
	return {
		questions = {
			{
				question = "hooks.rs and plugins.md disagree on two hooks. Which should the reference follow?",
				header = "Hooks",
				multi_select = multi,
				options = {
					{ label = "hooks.rs", description = "What the code does." },
					{ label = "plugins.md", description = "What the docs promised." },
				},
			},
		},
	}
end

local function several()
	return {
		questions = {
			lone(false).questions[1],
			{
				question = "Where else should a waiting question show?",
				header = "Surfaces",
				multi_select = true,
				options = {
					{ label = "Run list badge", description = "A mark on the run." },
					{ label = "Notification", description = "When the window is away." },
					{ label = "Parent run (Recommended)", description = "For child runs." },
				},
			},
			{
				question = "How long should a question hold the run?",
				header = "Timeout",
				options = {
					{ label = "5 minutes", description = "Short." },
					{ label = "Never", description = "Until you answer." },
				},
			},
		},
	}
end

-- The ask of `asked` after `steps`, each an action and its arguments.
local function ask_of(asked, steps)
	local run = t.run({ id = "r1", live = true })
	run:begin_tool("ask", asked, "c1")
	for _, step in ipairs(steps or {}) do
		run:action(step[1], step[2])
	end
	return run:view().calls.c1.body
end

t.screen("the ask lays out cleanly on the desktop and a phone", function(app)
	local cases = {
		{ "one question", ask_of(lone(false)), "plugins.md" },
		{ "several questions", ask_of(several()), "Next" },
		{ "a checklist", ask_of(several(), { { "go", { to = 1 } }, { "choose", { row = 0 } } }), "Back" },
		{
			"a note",
			ask_of(lone(false), { { "note-open", {} }, { "note-done", { text = "the code is newer" } } }),
			"Edit the note",
		},
		{ "the note open", ask_of(lone(false), { { "note-open", {} } }), "Add a note" },
		{
			"the review",
			ask_of(several(), { { "key", { key = "1" } }, { "own", { text = "the tray" } }, { "key", { key = "2" } } }),
			"Send answers",
		},
	}
	for _, size in ipairs(SIZES) do
		for _, case in ipairs(cases) do
			app[size](app)
			app:render_tree(case[2])
			app:assert_layout_clean()
			app:assert_visible(case[3])
			app:assert_visible("Decline")
		end
	end
end)

t.screen("the demo's asks lay out cleanly on the desktop and a phone", function(app)
	for _, size in ipairs(SIZES) do
		for _, screen in ipairs({ "inbox-ask", "ask", "ask-note", "ask-review" }) do
			app:open(screen)
			app[size](app)
			app:assert_layout_clean()
		end
	end
end)

t.screen_property("the ask's buttons carry out its actions, at any width", function(draw, app)
	local asked = draw(g.booleans()) and several() or lone(draw(g.booleans()))
	app:resize(draw(g.integers({ min = 360, max = 1440 })), 900)
	app:render_tree(ask_of(asked))
	app:assert_layout_clean()
	app:take_tree_actions()
	local clicked = draw(g.sampled_from({
		{ "Decline", "decline" },
		{ "Cancel the run", "heiko.cancel" },
		{ "Add a note", "note-open" },
		{ "hooks.rs", "choose" },
	}))
	app:click(clicked[1])
	local actions = app:take_tree_actions()
	t.equal(#actions, 1, "one click, one action")
	t.equal(actions[1].action, "luau/plugin/" .. clicked[2])
end, { cases = 15 })
