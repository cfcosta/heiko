-- The pages heiko-issues still draws itself (ADR 0075): an epic's graph
-- and the beads export. The board, the list and an issue's page are
-- heiko's, drawn from the book `project_data` gives.

local heiko = require("heiko")
local ui = heiko.ui
local graph = require("graph")
local issues = require("issues")
local beads = require("beads")

local M = {}

-- A done-when criterion's mark: met once done, else a goal.
function M.check(done)
	return ui.status(done and "met" or "goal")
end

-- The views this page has, the first the one it opens on.
local VIEWS = { { id = "graph", label = "Graph" }, { id = "beads", label = "Beads" } }

-- The view `params` names.
local function view_of(params)
	for _, view in ipairs(VIEWS) do
		if params.view == view.id then
			return view.id
		end
	end
	return VIEWS[1].id
end

-- An epic's issues as a map: blockers left of what they block, the
-- longest way to its last open issue in the accent.
local function graph_view(all, params)
	local map = graph.presentation(all, params)
	if not map.epic then
		return ui.empty("No epics: an epic's children show here as a graph.")
	end
	local picks = {}
	for _, id in ipairs(map.epics) do
		local to = table.clone(params)
		to.project, to.page, to.issue = nil, nil, nil
		to.view = "graph"
		to.epic = id
		table.insert(picks, id == map.epic and ui.rich("**" .. id .. "**") or ui.link(id, "board", { params = to }))
	end
	return ui.stack({
		ui.row(picks),
		ui.row({
			ui.heading(map.title),
			ui.bars(map.done, { total = math.max(map.total, 1) }),
			ui.mono(map.done .. "/" .. map.total),
		}),
		ui.graph(map.nodes, map.edges, 16),
	})
end

function M.board_page(params, _model, _env)
	local ok, all = pcall(issues.all, heiko.store)
	if not ok then
		return ui.empty("Issues are unavailable.")
	end
	if view_of(params) == "beads" then
		return ui.stack({
			ui.heading("Export"),
			ui.code("json", beads.export(all)),
			ui.heading("Import"),
			ui.input("import", { placeholder = "beads' JSONL", multiline = true, submit = "import" }),
		})
	end
	return graph_view(all, params)
end

return M
