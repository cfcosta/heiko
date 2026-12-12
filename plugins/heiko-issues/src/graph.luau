-- The issue graph (ADR 0048, ADR 0075): issues, the links between
-- them, the column each shows in, what is ready, cycles, epics and ids.
-- Plain functions over a table of issues by id: no store, no clock, so
-- the graph laws can call each with what they draw.
--
-- An issue is `{ id, title, description, criteria = { { text, done } },
-- type, priority, column, blocked, close_reason, labels, comments =
-- { { at, by, text } }, created, updated, closed, maker, made_in, runs,
-- links = { { id, kind } } }`. Times are seconds since 1970. `column`
-- is the one it is kept in; the one it shows in is `graph.shown`: a
-- Ready issue that waits on an issue not Done shows in Blocked. A link
-- is kept on the issue it points from: `{ id = "is-1", kind = "blocks" }`
-- on is-2 says is-1 blocks is-2; `parent` names the epic, `found_while`
-- the issue being worked when this one was filed, `related` anything.

local graph = {}

graph.TYPES = { bug = true, feature = true, task = true, epic = true, chore = true }
graph.KINDS = { blocks = true, parent = true, found_while = true, related = true }

-- The board's columns, in its order.
graph.COLUMNS = {
	{ id = "ready", title = "Ready" },
	{ id = "in_progress", title = "In progress" },
	{ id = "in_review", title = "In review" },
	{ id = "blocked", title = "Blocked" },
	{ id = "done", title = "Done" },
}

-- A column's title, by its id.
graph.TITLES = {}
for _, column in ipairs(graph.COLUMNS) do
	graph.TITLES[column.id] = column.title
end

-- The ids of `issues`, in order.
function graph.ids(issues)
	local ids = {}
	for id in pairs(issues) do
		table.insert(ids, id)
	end
	table.sort(ids)
	return ids
end

-- What `issue` links to of `kind`, in the order kept.
function graph.links(issue, kind)
	local out = {}
	for _, link in ipairs(issue.links or {}) do
		if link.kind == kind then
			table.insert(out, link.id)
		end
	end
	return out
end

-- The issues that block `id` and are not Done, in id order.
function graph.blockers(issues, id)
	local out = {}
	for _, by in ipairs(graph.links(issues[id], "blocks")) do
		local blocker = issues[by]
		if blocker and blocker.column ~= "done" then
			table.insert(out, by)
		end
	end
	table.sort(out)
	return out
end

-- The column `id` shows in: the one it is kept in, but Blocked for a
-- Ready issue that waits on an issue not Done.
function graph.shown(issues, id)
	local issue = issues[id]
	if issue.column == "ready" and #graph.blockers(issues, id) > 0 then
		return "blocked"
	end
	return issue.column
end

-- Whether `id` is ready: kept in Ready, and waiting on nothing.
function graph.is_ready(issues, id)
	return graph.shown(issues, id) == "ready"
end

-- Whether `id` shows as blocked: kept so, or Ready and waiting.
function graph.is_blocked(issues, id)
	return graph.shown(issues, id) == "blocked"
end

-- Sorts ids as ready issues are: by priority, then age, then id.
function graph.by_priority(issues, ids)
	table.sort(ids, function(a, b)
		local x, y = issues[a], issues[b]
		if x.priority ~= y.priority then
			return x.priority < y.priority
		end
		if x.created ~= y.created then
			return x.created < y.created
		end
		return a < b
	end)
	return ids
end

-- What matches `filter`: `{ label?, type?, priority? }`.
local function matches(issue, filter)
	if not filter then
		return true
	end
	if filter.type and issue.type ~= filter.type then
		return false
	end
	if filter.priority and issue.priority ~= filter.priority then
		return false
	end
	if filter.label then
		local found = false
		for _, label in ipairs(issue.labels or {}) do
			if label == filter.label then
				found = true
			end
		end
		if not found then
			return false
		end
	end
	return true
end
graph.matches = matches

-- The ids of the issues shown in `column`, sorted, those `filter` keeps.
function graph.in_column(issues, column, filter)
	local out = {}
	for id, issue in pairs(issues) do
		if graph.shown(issues, id) == column and matches(issue, filter) then
			table.insert(out, id)
		end
	end
	return graph.by_priority(issues, out)
end

-- The ready issues' ids, sorted, those `filter` keeps.
function graph.ready(issues, filter)
	return graph.in_column(issues, "ready", filter)
end

-- The issues shown blocked, sorted as ready ones are.
function graph.blocked(issues, filter)
	return graph.in_column(issues, "blocked", filter)
end

-- What `id` blocks: the issues with a `blocks` link from it, in order.
function graph.blocking(issues, id)
	local out = {}
	for other, issue in pairs(issues) do
		for _, by in ipairs(graph.links(issue, "blocks")) do
			if by == id then
				table.insert(out, other)
			end
		end
	end
	table.sort(out)
	return out
end

-- The way from `from` to `to` through `blocks` links, blocker to what
-- it blocks, as a list of ids from `from` to `to`; nil if there is none.
function graph.path(issues, from, to)
	local came = { [from] = false }
	local queue = { from }
	local at = 1
	while queue[at] do
		local id = queue[at]
		at += 1
		if id == to then
			local path = {}
			local step = id
			while step do
				table.insert(path, 1, step)
				step = came[step] or nil
			end
			return path
		end
		for _, next in ipairs(graph.blocking(issues, id)) do
			if came[next] == nil then
				came[next] = id
				table.insert(queue, next)
			end
		end
	end
	return nil
end

-- Whether `blocker` may block `id`: true, or false and the path that
-- would close a cycle, as text.
function graph.may_block(issues, blocker, id)
	if blocker == id then
		return false, id .. " cannot block itself"
	end
	local back = graph.path(issues, id, blocker)
	if back then
		table.insert(back, id)
		return false, "that closes a cycle: " .. table.concat(back, " blocks ")
	end
	return true
end

-- An epic's children, in id order.
function graph.children(issues, epic)
	local out = {}
	for id, issue in pairs(issues) do
		for _, parent in ipairs(graph.links(issue, "parent")) do
			if parent == epic then
				table.insert(out, id)
			end
		end
	end
	table.sort(out)
	return out
end

-- An epic's children Done, out of all.
function graph.progress(issues, epic)
	local children = graph.children(issues, epic)
	local done = 0
	for _, id in ipairs(children) do
		if issues[id].column == "done" then
			done += 1
		end
	end
	return done, #children
end

local function selected_epic(all, wanted)
	local epics = {}
	for id, issue in pairs(all) do
		if issue.type == "epic" then
			table.insert(epics, id)
		end
	end
	table.sort(epics)
	if #epics == 0 then
		return epics, nil
	end
	local epic = wanted or epics[1]
	if not all[epic] or all[epic].type ~= "epic" then
		epic = epics[1]
	end
	return epics, epic
end

-- The selected epic's picker, progress and graph. Both pages and
-- bounded project snapshots can supply the same issue map.
function graph.presentation(all, params)
	local epics, epic = selected_epic(all, params.epic)
	if not epic then
		return { epics = epics, nodes = {}, edges = {}, done = 0, total = 0 }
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
	return {
		epics = epics,
		epic = epic,
		title = all[epic].title,
		done = done,
		total = total,
		nodes = nodes,
		edges = edges,
	}
end

-- The selected epic and the records needed to interpret its stored links.
-- The host supplies only the fields declared in the public graph schema.
function graph.project(records, params)
	local all = {}
	for id, record in pairs(records) do
		all[id] = { type = record.fields.type, links = record.links }
	end
	local picker, epic = selected_epic(all, params.epic)
	if #picker > params.limit then
		return { status = "incomplete", reason = "bounds" }
	end
	local selected = {}
	if epic then
		local queued = { [epic] = true }
		local queue = { epic }
		local function add(id)
			if not queued[id] then
				queued[id] = true
				table.insert(queue, id)
			end
		end
		for _, child in ipairs(graph.children(all, epic)) do
			add(child)
		end
		local at = 1
		while queue[at] do
			if #queue > params.limit then
				return { status = "incomplete", reason = "bounds" }
			end
			local id = queue[at]
			local record = records[id]
			if not record then
				return { status = "incomplete", reason = "link_closure" }
			end
			if #record.links > params.link_limit then
				return { status = "incomplete", reason = "bounds" }
			end
			for _, link in ipairs(record.links) do
				if link.kind == "blocks" or link.kind == "parent" then
					add(link.id)
				end
			end
			selected[id] = record
			at += 1
		end
	end
	return { status = "complete", epic = epic, picker = array(picker), records = selected }
end

-- Whether `id` may go to Done: an epic once its children all have.
function graph.may_close(issues, id)
	local issue = issues[id]
	if issue.type ~= "epic" then
		return true
	end
	local done, all = graph.progress(issues, id)
	if done < all then
		return false, id .. " has " .. (all - done) .. " of its " .. all .. " children not done"
	end
	return true
end

-- FNV-1a over `text`, as eight hex digits.
function graph.fnv(text)
	local hash = 2166136261
	for at = 1, #text do
		hash = bit32.bxor(hash, string.byte(text, at))
		-- Times 16777619, which is 2^24 + 403, kept exact in a double.
		hash = ((hash % 256) * 16777216 + hash * 403) % 4294967296
	end
	return string.format("%08x", hash)
end

-- A new issue's id: `is-` and the first four hex digits of `hash(seed)`,
-- more when those are taken, then of the seed hashed again, and past
-- that the whole digest and a counter; never one in `taken` (the ids
-- there are and were). `hash` is `graph.fnv` but in tests.
function graph.new_id(taken, seed, hash)
	hash = hash or graph.fnv
	local digest
	for round = 0, 3 do
		digest = hash(round == 0 and seed or (seed .. "#" .. round))
		for length = 4, #digest do
			local id = "is-" .. string.sub(digest, 1, length)
			if not taken[id] then
				return id
			end
		end
	end
	local n = 1
	while taken["is-" .. digest .. string.format("%x", n)] do
		n += 1
	end
	return "is-" .. digest .. string.format("%x", n)
end

-- The id of `parent`'s next child: its id, a dot, and one past the
-- highest number any child has or had.
function graph.child_id(taken, parent)
	local highest = 0
	local prefix = parent .. "."
	for id in pairs(taken) do
		if string.sub(id, 1, #prefix) == prefix then
			local n = tonumber(string.match(string.sub(id, #prefix + 1), "^(%d+)$"))
			if n and n > highest then
				highest = n
			end
		end
	end
	return prefix .. (highest + 1)
end

-- The criteria of `issue` checked, out of all.
function graph.checked(issue)
	local done = 0
	for _, criterion in ipairs(issue.criteria or {}) do
		if criterion.done then
			done += 1
		end
	end
	return done, #(issue.criteria or {})
end

return graph
