local heiko = require("@heiko")
local ui = heiko.ui

local graph = {}

local messages: { [string]: string? } = {
	missing = "There is no shared graph for this project.",
	loading = "Waiting for this epic’s graph.",
	denied = "Graph access is unavailable.",
	stale = "The available graph belongs to a different selection.",
	incomplete = "The latest graph is incomplete.",
	cached = "Showing a saved graph.",
}

local function epic_route(project: string, id: string): heiko.Route
	return {
		route = "plugin",
		address = {
			package = "heiko-luau-plugins",
			page = "luau-plugins",
			params = { entry = "heiko-issues", page = "board", view = "graph", project = project, epic = id },
		},
	}
end

local function links(record: heiko.IssueGraphRecord, kind: string): { string }
	local ids = {}
	local seen = {}
	for _, link in record.links do
		if link.kind == kind and not seen[link.id] then
			seen[link.id] = true
			table.insert(ids, link.id)
		end
	end
	return ids
end

local function add_picker(
	children: { heiko.Piece },
	projection: heiko.IssueGraphProjection,
	project: string,
	width: number,
	navigation: heiko.Navigation
)
	local line: { heiko.Piece } = {}
	local columns = math.clamp(math.floor(width / 140), 1, 8)
	for _, id in projection.picker do
		local binding = { kind = "navigate_route", route = epic_route(project, id) }
		table.insert(line, ui.button(id, binding, "epic-" .. id))
		if #line == columns then
			table.insert(children, ui.row(line))
			line = {}
		end
	end
	if #line > 0 then
		table.insert(children, ui.row(line))
	end
end

function graph.render(view: heiko.IssueGraph, width: number, _navigation: heiko.Navigation): heiko.Piece
	local children = { ui.text("Issues graph"), ui.button("Back", { kind = "back" }, "issues-graph-back") }
	local message = messages[view.state]
	if message then
		table.insert(children, ui.text(message))
	end
	local projection = view.projection
	if type(projection) ~= "table" or projection.status ~= "complete" then
		return ui.stack(children)
	end
	add_picker(children, projection, view.project, width, _navigation)
	local epic = projection.epic
	if type(epic) ~= "string" then
		if view.state == "ready" or view.state == "cached" then
			table.insert(children, ui.text("No epics in this project."))
		end
		return ui.stack(children)
	end
	if view.requested and view.requested ~= epic then
		return ui.stack(children)
	end

	local records = projection.records
	local members = {}
	for id, record in records do
		for _, parent in ipairs(links(record, "parent")) do
			if parent == epic then
				table.insert(members, id)
				break
			end
		end
	end
	table.sort(members)
	local layout = ui.dependency_layout(members, function(id)
		return links(records[id], "blocks")
	end, function(id)
		return records[id].fields.column == "done"
	end)
	table.insert(children, ui.text(records[epic].fields.title))
	table.insert(children, ui.text(string.format("%d of %d complete", layout.done, layout.total)))
	if #layout.edges > view.edge_limit then
		table.insert(children, ui.text("This graph has too many dependencies to display."))
		return ui.stack(children)
	end
	if layout.total > 0 then
		for _, node in ipairs(layout.nodes) do
			node.binding = { kind = "navigate_route", route = { route = "issue", issue = node.id } }
		end
		table.insert(children, ui.graph({ key = "issues-graph", nodes = layout.nodes, edges = layout.edges }))
	elseif view.state == "ready" or view.state == "cached" then
		table.insert(children, ui.text("This epic has no issues."))
	end
	return ui.stack(children)
end

return table.freeze(graph)
