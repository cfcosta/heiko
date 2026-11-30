-- Board, list, graph, beads, and issue-panel UI views for heiko-issues (ADR 0048).

local heiko = require("heiko")
local ui = heiko.ui
local graph = require("graph")
local issues = require("issues")
local beads = require("beads")
local time = require("time")
local tx = require("tx")

local M = {}

local TONE = { [0] = "bad", [1] = "warn", [2] = "info", [3] = "neutral", [4] = "neutral" }

-- A priority on a square, outlined in its tone; the last two are quiet.
function M.priority(issue)
	local tone = TONE[issue.priority]
	return ui.square("P" .. issue.priority, tone ~= "neutral" and "outlined" or "quiet", tone)
end

-- A done-when criterion, or a step, as a square: ticked once done, else
-- `label`, outlined while it is the one worked on.
function M.check(done, label, current)
	if done then
		return ui.square("✓", "filled", "good")
	end
	return ui.square(label or "", current and "outlined" or "quiet", "info")
end

-- What the board's columns are, and which an issue is in at `at`.
M.COLUMNS = {
	{ id = "ready", title = "Ready" },
	{ id = "in_progress", title = "In progress" },
	{ id = "blocked", title = "Blocked" },
	{ id = "done", title = "Done" },
}

function M.column_of(all, id, at)
	local issue = all[id]
	if issue.status == "closed" then
		return "done"
	end
	if issue.status == "in_progress" then
		return "in_progress"
	end
	if graph.is_blocked(all, id, at) then
		return "blocked"
	end
	if graph.is_ready(all, id, at) then
		return "ready"
	end
	return nil -- deferred: shown only through a filter
end

local function day_start(at)
	return at - at % 86400
end

-- The filter a page's params name: `label`, `type`, `priority`.
local function page_filter(params)
	return {
		label = params.label,
		type = params.type,
		priority = params.priority and tonumber(params.priority) or nil,
	}
end

local function issue_link(issue, params, label)
	local to = table.clone(params)
	to.issue = issue.id
	to.repo = nil
	to.page = nil
	return ui.link(label or issue.id, "board", { params = to })
end

-- One card of the board.
local function card(all, issue, column, params)
	local head = ui.row({
		M.priority(issue),
		issue_link(issue, params),
		ui.toned(issue.type, "neutral", true),
	})
	local lines = { head, ui.text(issue.title) }
	if #(issue.labels or {}) > 0 then
		table.insert(lines, ui.mono(table.concat(issue.labels, " · ")))
	end
	if column == "in_progress" and issue.claim then
		table.insert(lines, ui.toned("run " .. issue.claim, "info"))
	elseif column == "blocked" then
		local waits = graph.blockers(all, issue.id)
		table.insert(lines, ui.toned("waits on " .. (#waits > 0 and table.concat(waits, ", ") or (issue.blocked or "")), "warn"))
	elseif column == "done" and issue.close_reason then
		table.insert(lines, ui.toned(issue.close_reason, "good"))
	end
	local done, total = graph.checked(issue)
	if total > 0 then
		table.insert(lines, ui.row({ ui.ticks(done, total, "good"), ui.mono(done .. "/" .. total) }))
	end
	if column == "ready" then
		table.insert(lines, ui.button("start a run", "start", { issue = issue.id }, "secondary"))
	end
	return { id = issue.id, children = lines }
end

-- The links that switch the page's view and filters.
local function header(params, ready)
	local function to(changes)
		local next = table.clone(params)
		next.repo = nil
		next.page = nil
		next.issue = nil
		for key, value in pairs(changes) do
			next[key] = value ~= false and value or nil
		end
		return next
	end
	local view = params.view or "board"
	local links = {}
	for _, name in ipairs({ "board", "list", "graph", "beads" }) do
		local label = name:sub(1, 1):upper() .. name:sub(2)
		if name == view then
			table.insert(links, ui.rich("**" .. label .. "**"))
		else
			table.insert(links, ui.link(label, "board", { params = to({ view = name }) }))
		end
	end
	table.insert(links, ui.text("·"))
	for _, chip in ipairs({ { "p0", { priority = "0" } }, { "bugs", { type = "bug" } }, { "all done", { done = "all" } } }) do
		local on = true
		for key, value in pairs(chip[2]) do
			if params[key] ~= value then
				on = false
			end
		end
		local changes = {}
		for key, value in pairs(chip[2]) do
			changes[key] = on and false or value
		end
		table.insert(links, ui.link((on and "✓ " or "") .. chip[1], "board", { params = to(changes) }))
	end
	if params.label then
		table.insert(links, ui.link("✓ label:" .. params.label, "board", { params = to({ label = false }) }))
	end
	return ui.row({ ui.title("Issues"), ui.stamp(ready .. " ready", "good"), ui.spacer(), table.unpack(links) })
end

local function board_view(all, at, params)
	local filter = page_filter(params)
	local columns = {}
	for _, column in ipairs(M.COLUMNS) do
		columns[column.id] = {}
	end
	for id, issue in pairs(all) do
		local column = M.column_of(all, id, at)
		if params.deferred == "all" and issue.status == "deferred" and column == nil then
			column = "ready"
		end
		if column == "done" and params.done ~= "all" and (issue.closed or 0) < day_start(at) then
			column = nil
		end
		if column and graph.matches(issue, filter) then
			table.insert(columns[column], id)
		end
	end
	local out = {}
	for _, column in ipairs(M.COLUMNS) do
		local cards = {}
		for _, id in ipairs(graph.by_priority(all, columns[column.id])) do
			table.insert(cards, card(all, all[id], column.id, params))
		end
		table.insert(out, { id = column.id, title = column.title, cards = cards })
	end
	return ui.board(out, "move")
end

-- A section that does not fold, onto `out`: its head, with `meta` at
-- its end, then `children`.
local function headed(out, title, children, meta)
	table.insert(out, ui.header(title, { meta = meta }))
	for _, child in ipairs(children) do
		table.insert(out, child)
	end
end

-- An issue's panel: its run, description, criteria, links and actions.
local function panel(all, issue)
	local out = {
		ui.row({ M.priority(issue), ui.mono(issue.id), ui.toned(issue.type, "neutral", true), ui.stamp(issue.status, "neutral") }),
		ui.heading(issue.title),
	}
	if issue.claim then
		table.insert(out, ui.toned("held by the run " .. issue.claim, "info"))
	end
	if (issue.description or "") ~= "" then
		table.insert(out, ui.markdown(issue.description))
	end
	if #(issue.criteria or {}) > 0 then
		local rows = {}
		for n, criterion in ipairs(issue.criteria) do
			table.insert(rows, ui.row({
				M.check(criterion.done),
				ui.text(criterion.text),
				ui.spacer(),
				ui.button(criterion.done and "undo" or "done", "check", { id = issue.id, at = n, done = not criterion.done }),
			}))
		end
		headed(out, "Done when", rows)
	end
	local linked = {}
	for _, link in ipairs(issue.links or {}) do
		if all[link.id] then
			table.insert(linked, ui.text(link.kind .. " " .. link.id .. ": " .. all[link.id].title))
		end
	end
	for _, id in ipairs(graph.blocking(all, issue.id)) do
		table.insert(linked, ui.text("blocks " .. id .. ": " .. all[id].title))
	end
	if #linked > 0 then
		headed(out, "Links", linked)
	end
	local comments = {}
	for _, comment in ipairs(issue.comments or {}) do
		table.insert(
			comments,
			ui.rich(
				"**"
					.. heiko.text.escape_rich(comment.by)
					.. "** · "
					.. string.sub(time.iso(comment.at), 1, 16)
					.. "\n"
					.. heiko.text.escape_rich(comment.text)
			)
		)
	end
	table.insert(comments, ui.input("comment", {
		placeholder = issue.claim and "Comment, or steer the run that holds it" or "Comment",
		submit = "comment",
	}))
	headed(out, "Comments", comments)
	local actions = {}
	if issue.status == "closed" then
		table.insert(actions, ui.button("reopen", "reopen", { id = issue.id }))
	else
		if not issue.claim then
			table.insert(actions, ui.button("Start a run", "start", { issue = issue.id }, "primary"))
		end
		table.insert(actions, ui.button("close", "ask", { kind = "close", issue = issue.id }))
		table.insert(actions, ui.button("defer", "defer", { id = issue.id }))
		if issue.claim then
			table.insert(actions, ui.button("let go", "let_go", { id = issue.id }))
		end
	end
	table.insert(out, ui.row(actions))
	return ui.stack(out)
end

local GROUPS = {
	{ "in_progress", "Working now" },
	{ "ready", "Ready" },
	{ "blocked", "Blocked" },
	{ "done", "Done" },
}

local function list_view(all, at, params)
	local filter = page_filter(params)
	local out = {}
	for _, group in ipairs(GROUPS) do
		local ids = {}
		for id, issue in pairs(all) do
			if M.column_of(all, id, at) == group[1] and graph.matches(issue, filter) then
				if group[1] ~= "done" or params.done == "all" or (issue.closed or 0) >= day_start(at) then
					table.insert(ids, id)
				end
			end
		end
		local rows = {}
		for _, id in ipairs(graph.by_priority(all, ids)) do
			local issue = all[id]
			table.insert(rows, { issue_link(issue, params), "P" .. issue.priority, issue.title, issue.claim or "" })
		end
		if #rows > 0 then
			headed(out, group[2], { ui.table({ "Id", "P", "Title", "Run" }, rows) }, tostring(#rows))
		end
	end
	if #out == 0 then
		return ui.empty("No issues here yet: runs file them with issue_create.")
	end
	return ui.stack(out)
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
		to.repo, to.page, to.issue = nil, nil, nil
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
	-- The critical way: back from the deepest open member.
	local critical = {}
	local last
	for _, id in ipairs(members) do
		if all[id].status ~= "closed" and (last == nil or depth[id] > depth[last]) then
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
				tone = issue.status == "closed" and "good" or (critical[id] and "warn" or "neutral"),
				focus = critical[id] == true and issue.status ~= "closed",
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

-- What the person is asked before a move: why it closes, or what it
-- waits on.
local function asked(store, all)
	local ask = store.get("ask")
	if not ask or not all[ask.issue] then
		return nil
	end
	local issue = all[ask.issue]
	if ask.kind == "close" then
		return ui.modal("Close " .. issue.id, {
			ui.text(issue.title),
			ui.input("close-reason", { placeholder = "Why it closes", submit = "close" }),
		}, { dismiss = "cancel" })
	end
	return ui.modal(issue.id .. " waits on", {
		ui.text(issue.title),
		ui.input("block-on", { placeholder = "An issue's id, or what outside heiko", submit = "block" }),
	}, { dismiss = "cancel" })
end

function M.board_page(params, _model, env)
	local store = tx.STORE
	local ok, all = pcall(issues.all, store)
	if not ok then
		return ui.empty("Issues need the plugin's store.")
	end
	local at = heiko.now(env)
	local ready = #graph.ready(all, at)
	local view = params.view or "board"
	local body
	if view == "beads" then
		body = ui.stack({
			ui.heading("Export"),
			ui.code("json", beads.export(all)),
			ui.heading("Import"),
			ui.input("import", { placeholder = "beads' JSONL", multiline = true, submit = "import" }),
		})
	elseif view == "list" then
		body = list_view(all, at, params)
	elseif view == "graph" then
		body = graph_view(all, params)
	else
		body = board_view(all, at, params)
	end
	local parts = { header(params, ready) }
	if params.issue and all[params.issue] then
		local back = table.clone(params)
		back.issue, back.repo, back.page = nil, nil, nil
		table.insert(parts, ui.link("back", "board", { params = back }))
		table.insert(parts, panel(all, all[params.issue]))
	else
		table.insert(parts, body)
	end
	local modal = asked(store, all)
	if modal then
		table.insert(parts, modal)
	end
	return ui.stack(parts)
end

return M
