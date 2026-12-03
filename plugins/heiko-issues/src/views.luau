-- The pages heiko-issues still draws itself (ADR 0075): an epic's graph
-- and the beads export. The board, the list and an issue's page are
-- heiko's, drawn from the book `project_data` gives.

local heiko = require("heiko")
local ui = heiko.ui
local graph = require("graph")
local issues = require("issues")
local beads = require("beads")

local M = {}

-- A done-when criterion as a square: ticked once done.
function M.check(done)
	if done then
		return ui.square("✓", "filled", "good")
	end
	return ui.square("", "quiet", "info")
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

-- The page's head: its name, and the links that switch its view.
local function header(params)
	local view = view_of(params)
	local links = {}
	for _, other in ipairs(VIEWS) do
		if other.id == view then
			table.insert(links, ui.rich("**" .. other.label .. "**"))
		else
			table.insert(links, ui.link(other.label, "board", { params = { view = other.id } }))
		end
	end
	return ui.row({ ui.title("Issues"), ui.spacer(), table.unpack(links) })
end

-- An epic's issues as a map: blockers left of what they block, the
-- longest way to its last open issue in the accent.
local function graph_view(all, params)
	local epics = {}
	for id, issue in pairs(all) do
		if issue.type == "epic" then
			table.insert(epics, id)
		end
	end
	table.sort(epics)
	if #epics == 0 then
		return ui.empty("No epics: an epic's children show here as a graph.")
	end
	local epic = params.epic or epics[1]
	if not all[epic] then
		epic = epics[1]
	end
	local picks = {}
	for _, id in ipairs(epics) do
		local to = table.clone(params)
		to.project, to.page, to.issue = nil, nil, nil
		to.view = "graph"
		to.epic = id
		table.insert(picks, id == epic and ui.rich("**" .. id .. "**") or ui.link(id, "board", { params = to }))
	end
	local members = graph.children(all, epic)
	local member = {}
	for _, id in ipairs(members) do
		member[id] = true
	end
	-- Each member's depth: the longest way to it through blockers.
	local depth = {}
	local function depth_of(id, seen)
		if depth[id] then
			return depth[id]
		end
		seen = seen or {}
		if seen[id] then
			return 0
		end
		seen[id] = true
		local d = 0
		for _, by in ipairs(graph.links(all[id], "blocks")) do
			if member[by] then
				d = math.max(d, depth_of(by, seen) + 1)
			end
		end
		depth[id] = d
		return d
	end
	local deepest = 0
	for _, id in ipairs(members) do
		deepest = math.max(deepest, depth_of(id))
	end
	local rows = {}
	for _, id in ipairs(members) do
		rows[depth[id]] = rows[depth[id]] or {}
		table.insert(rows[depth[id]], id)
	end
	-- The critical way: back from the deepest member not Done.
	local critical = {}
	local last
	for _, id in ipairs(members) do
		if all[id].column ~= "done" and (last == nil or depth[id] > depth[last]) then
			last = id
		end
	end
	while last do
		critical[last] = true
		local before
		for _, by in ipairs(graph.links(all[last], "blocks")) do
			if member[by] and depth[by] == depth[last] - 1 then
				before = by
			end
		end
		last = before
	end
	local nodes, edges = {}, {}
	for d = 0, deepest do
		local here = rows[d] or {}
		for n, id in ipairs(here) do
			local issue = all[id]
			table.insert(nodes, {
				id = id,
				label = id,
				x = (d + 0.5) / (deepest + 1),
				y = n / (#here + 1),
				tone = issue.column == "done" and "good" or (critical[id] and "warn" or "neutral"),
				focus = critical[id] == true and issue.column ~= "done",
			})
			for _, by in ipairs(graph.links(issue, "blocks")) do
				if member[by] then
					table.insert(edges, { by, id })
				end
			end
		end
	end
	local done, total = graph.progress(all, epic)
	return ui.stack({
		ui.row(picks),
		ui.row({
			ui.heading(all[epic].title),
			ui.ticks(done, math.max(total, 1), "good"),
			ui.mono(done .. "/" .. total),
		}),
		ui.graph(nodes, edges, 16),
	})
end

function M.board_page(params, _model, _env)
	local ok, all = pcall(issues.all, heiko.store)
	if not ok then
		return ui.empty("Issues need the plugin's store.")
	end
	local body
	if view_of(params) == "beads" then
		body = ui.stack({
			ui.heading("Export"),
			ui.code("json", beads.export(all)),
			ui.heading("Import"),
			ui.input("import", { placeholder = "beads' JSONL", multiline = true, submit = "import" }),
		})
	else
		body = graph_view(all, params)
	end
	return ui.stack({ header(params), body })
end

return M
