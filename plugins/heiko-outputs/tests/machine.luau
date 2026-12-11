-- One output's lifecycle as a machine, on hegel, against a model of what
-- the person may save: every hand-over is the next version and waits to
-- be saved; a save keeps the copy it saved and says where; nothing is
-- saved that was never handed over.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local outputs = require("outputs")

t.machine_of("each hand-over is a new version, saved only once the person saves it", outputs.machine, {
	events = {
		hand = g.records({
			run = g.just("r1"),
			path = g.sampled_from({ "out/report.md", "plot.png" }),
			blob = g.records({ id = g.from_regex("[a-f0-9]{4}"), size_bytes = g.integers({ min = 0, max = 9000000 }) }),
			title = g.optional(g.from_regex("[A-Za-z ]{1,12}")),
			at = g.integers({ min = 0, max = 2000000000 }),
		}),
		save = g.records({ saved = g.from_regex("/home/a/Downloads/[a-z]{1,8}( \\([2-9]\\))?\\.md") }),
	},
	weights = { hand = 2, save = 3 },
	init = function()
		return { version = 0, blob = nil, saved = nil, first = nil }
	end,
	event = function(model, e)
		if e.event == "hand" then
			model.version += 1
			model.blob = e.blob
			model.saved = nil
			model.first = model.first or e.at
		elseif e.event == "save" and model.version > 0 then
			model.saved = e.saved
		end
	end,
	invariant = function(state, model)
		t.equal(state.version or 0, model.version, "the version")
		t.equal(state.blob, model.blob, "the copy is the last one handed over")
		t.equal(state.saved, model.saved, "saved only after a save of this version")
		t.equal(state.first, model.first, "when it was first handed over")
		if state.state ~= "none" then
			t.equal(state.size, state.blob.size_bytes, "its size is its copy's")
		end
	end,
})

t.case("handing over again after a save is a version not saved yet", function()
	local one = outputs.record("r1", "a.md", { id = "x", size_bytes = 1 }, nil, nil, 10, nil)
	one = outputs.saved(one, "/home/a/Downloads/a.md")
	t.equal(one.state, "saved")
	local again = outputs.record("r1", "a.md", { id = "y", size_bytes = 2 }, nil, nil, 20, one)
	t.equal(again.state, "handed")
	t.equal(again.version, 2)
	t.equal(again.first, 10)
	t.equal(again.saved, nil)
end)

t.case("nothing handed over is nothing saved", function()
	t.equal(outputs.saved(outputs.machine.initial, "/x"), outputs.machine.initial)
end)

t.case("paths stay in the workspace", function()
	t.equal(outputs.path(" ./a/b.md "), "a/b.md")
	t.equal(select(1, outputs.path("a/../../b")), nil)
	t.equal(select(1, outputs.path("~/x")), nil)
	t.equal(outputs.name("a/b/c.tar.gz"), "c.tar.gz")
end)
