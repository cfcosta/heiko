local heiko = require("heiko")
local t = heiko.test

t.case("adds what the person types", function()
	local run = t.run({})
	run:action("add", { text = "write the notes" })
	t.equal(run.state.items, { { text = "write the notes", done = false } })
end)

t.case("marks one done", function()
	local run = t.run({ state = { items = { { text = "a", done = false } } } })
	run:action("done", { at = 1 })
	t.equal(run.state.items[1].done, true)
end)

t.case("its row says how many are left", function()
	local run = t.run({ state = { items = { { text = "a", done = false }, { text = "b", done = true } } } })
	t.equal(run:view().row, { line = "1 to do" })
	t.equal(t.run({}):view().row, nil)
end)

t.case("renders empty state, progress, metrics, disclosure, and completion alert", function()
	local ui = heiko.ui

	local empty_page = t.run({}):view().page
	t.equal(empty_page.children[1], ui.empty("No to-dos yet. Add one below."))

	local mixed = t.run({
		state = { items = { { text = "write docs", done = false }, { text = "run tests", done = true } } },
	}):view().page
	t.equal(mixed.children[1], ui.row({
		ui.metric("Open", 1, { tone = "info" }),
		ui.metric("Done", 1, { tone = "good" }),
	}))
	t.equal(mixed.children[2], ui.progress(50, { label = "1 of 2 done", tone = "info" }))
	t.equal(mixed.children[4], ui.disclosure("Completed (1)", { ui.toned("run tests", "neutral") }))

	local all_done = t.run({
		state = { items = { { text = "ship", done = true } } },
	}):view().page
	t.equal(all_done.children[2], ui.progress(100, { label = "1 of 1 done", tone = "good" }))
	t.equal(all_done.children[3], ui.alert("good", "Everything on the list is done."))
end)
