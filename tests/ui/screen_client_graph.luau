local t = require("heiko").test

local function exact(app, text, kind)
	local matches = {}
	for _, el in ipairs(app:elements()) do
		if el.text == text and (kind == nil or el.kind == kind) then
			table.insert(matches, el)
		end
	end
	return matches
end

local function require_graph_root(app)
	local root = app:root()
	assert(root.kind == "luau" and root.owner.package == "heiko-default-root", "expected the packaged graph root")
	assert(root.owner.contribution == "window" and #root.digest == 64, "the installed graph owner was not verified")
	assert(not root.body_adapter, "Issues Graph fell back to the legacy page")
	return root.platform
end

local function button(app, name)
	local buttons = exact(app, name, "button")
	assert(#buttons == 1, "expected one accessible " .. name .. " button")
	return buttons[1].id
end

local function graph(app)
	assert(#exact(app, "Epic E", "text") == 1)
	assert(#exact(app, "1 of 2 complete", "text") == 1)
	local edge = exact(app, "A → B", "img")
	assert(#edge == 1 and edge[1].id == "graph-edges", "expected a single drawn A to B edge")
	button(app, "A")
	return button(app, "B")
end

t.screen("client_graph_page keeps the epic and project through local node navigation", function(app)
	app:open("client-graph-ready")
	require_graph_root(app)
	graph(app)
	app:take_events()
	app:click(button(app, "E"))
	assert(app:route():find('"epic": "E"', 1, true))
	assert(app:route():find('"project": "graph-work"', 1, true))
	app:click(graph(app))
	assert(app:route():find('issue: "B"', 1, true))
	app:click(button(app, "← Issues"))
	require_graph_root(app)
	assert(app:route():find('"epic": "E"', 1, true))
	assert(app:route():find('"project": "graph-work"', 1, true))
	graph(app)
	assert(#app:take_events() == 0, "graph navigation emitted a host event")
end)

t.screen("client_graph_page distinguishes unavailable data from an empty graph", function(app)
	app:open("client-graph-book-only")
	local platform = require_graph_root(app)
	local cases = {
		{ "client-graph-book-only", "There is no shared graph for this project." },
		{ "client-graph-other-project", platform == "phone" and "Graph access is unavailable." or "There is no shared graph for this project." },
		{ "client-graph-interrupted", "The latest graph is incomplete." },
		{ "client-graph-loading", platform == "phone" and "Waiting for this epic’s graph." or "There is no shared graph for this project." },
	}
	for _, case in ipairs(cases) do
		app:open(case[1])
		require_graph_root(app)
		assert(#exact(app, case[2], "text") == 1, "missing graph status for " .. case[1])
		assert(#exact(app, "No epics in this project.", "text") == 0)
		assert(#exact(app, "Epic E", "text") == 0)
		assert(#exact(app, "A → B", "img") == 0)
	end

	app:open("client-graph-ready")
	app:click(button(app, "Z"))
	require_graph_root(app)
	local waiting = platform == "phone" and "The available graph belongs to a different selection." or "Waiting for this epic’s graph."
	assert(#exact(app, waiting, "text") == 1)
	assert(#exact(app, "A → B", "img") == 0)

	app:open("client-graph-empty")
	require_graph_root(app)
	assert(#exact(app, "No epics in this project.", "text") == 1)
	assert(#exact(app, "A → B", "img") == 0)
end)
