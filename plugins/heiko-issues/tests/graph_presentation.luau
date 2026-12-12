local heiko = require("heiko")
local graph = require("graph")
local t = heiko.test

local function sample(order)
	local records = {
		E = { id = "E", type = "epic", title = "An epic", column = "ready", links = {} },
		A = { id = "A", type = "task", title = "Blocker", column = "ready", links = {
			{ kind = "parent", id = "E" },
		} },
		B = { id = "B", type = "task", title = "Blocked", column = "ready", links = {
			{ kind = "parent", id = "E" },
			{ kind = "blocks", id = "A" },
		} },
	}
	local all = {}
	for _, id in ipairs(order) do all[id] = records[id] end
	return all
end

t.case("client_graph_pure lays out the same directed graph through the legacy page", function()
	local original = { "E", "A", "B" }
	local result = graph.presentation(sample(original), { epic = "E" })
	t.equal(result.epics, { "E" })
	t.equal(result.title, "An epic")
	t.equal(result.done, 0)
	t.equal(result.total, 2)
	t.equal(result.nodes, {
		{ id = "A", label = "A", x = 0.25, y = 0.5, tone = "warn", focus = true },
		{ id = "B", label = "B", x = 0.75, y = 0.5, tone = "warn", focus = true },
	})
	t.equal(result.edges, { { "A", "B" } })

	local expected_tree = heiko.ui.stack({
		heiko.ui.row({ heiko.ui.rich("**E**") }),
		heiko.ui.row({ heiko.ui.heading("An epic"), heiko.ui.bars(0, { total = 2 }), heiko.ui.mono("0/2") }),
		heiko.ui.graph(result.nodes, { { "A", "B" } }, 16),
	})
	for _, order in ipairs({ original, { "B", "A", "E" }, { "A", "E", "B" } }) do
		local all = sample(order)
		t.equal(graph.presentation(all, { epic = "E" }), result)
		local run = t.run({})
		run:call(function()
			heiko.store.transact(function(store)
				for _, id in ipairs(order) do store.put("issue/" .. id, all[id]) end
			end)
		end)
		t.equal(run:page("board", { view = "graph", epic = "E" }), expected_tree)
	end
end)

t.case("client_graph_pure handles missing and empty epics, cycles, and finished children", function()
	local all = sample({ "A", "B" })
	t.equal(graph.presentation(all, { epic = "A" }), {
		epics = {}, done = 0, total = 0, nodes = {}, edges = {},
	})
	local empty = graph.presentation(sample({ "E" }), { epic = "missing" })
	t.equal(empty.epic, "E")
	t.equal(empty.nodes, {})
	t.equal(empty.edges, {})
	t.equal(empty.total, 0)
	all = sample({ "B", "E", "A" })
	t.equal(graph.presentation(all, { epic = "A" }).epic, "E")
	t.equal(graph.presentation(all, { epic = "missing" }).epic, "E")

	all.A.column = "done"
	local finished = graph.presentation(all, {})
	t.equal({ finished.done, finished.total }, { 1, 2 })
	t.equal(finished.nodes[1].tone, "good")
	t.equal(finished.nodes[1].focus, false)
	t.equal(finished.edges, { { "A", "B" } })
	table.insert(all.A.links, { kind = "blocks", id = "B" })
	local cycle = graph.presentation(all, {})
	t.equal(cycle.edges, { { "A", "B" }, { "B", "A" } })
	t.equal(#cycle.nodes, 2)
	all.B.links = {{ kind = "blocks", id = "A" }}
	local unrelated = graph.presentation(all, {})
	t.equal(#unrelated.nodes, 1)
	t.equal(unrelated.edges, {})
end)
