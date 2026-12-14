-- heiko-issues (ADR 0048, ADR 0075): persistent issues a project keeps
-- across runs, like beads. An issue is work that changes code: a run
-- starts on one, or opens one once its work turns to changing code,
-- and an issue keeps the runs that worked on it. A run has beads' tool set but moves
-- no issue: it proposes a move, and the person confirms it. heiko draws
-- the board, the list and an issue's page from the book this gives as
-- `project_data().issues`; the plugin draws the graph, the beads export
-- and the band over a run's composer.
local heiko = require("heiko")
local ui = heiko.ui
local graph = require("graph")
local issues = require("issues")
local beads = require("beads")
local time = require("time")
local views = require("views")

local opt = heiko.values.opt
local check = views.check

local ISSUES_SEARCH = heiko.search.namespace("issues")
local ISSUES_META = heiko.search.namespace("issues_meta")
local ISSUE_PREFIX = "issue/"

-- Builds the Tantivy document fields for `issue` given the project's full map `all`.
local function issue_doc(all, issue)
	local body_parts = {}
	if type(issue.description) == "string" and issue.description ~= "" then
		table.insert(body_parts, issue.description)
	end
	for _, criterion in ipairs(issue.criteria or {}) do
		if type(criterion.text) == "string" and criterion.text ~= "" then
			table.insert(body_parts, criterion.text)
		end
	end
	for _, comment in ipairs(issue.comments or {}) do
		if type(comment.text) == "string" and comment.text ~= "" then
			table.insert(body_parts, comment.text)
		end
	end
	if type(issue.blocked) == "string" and issue.blocked ~= "" then
		table.insert(body_parts, issue.blocked)
	end
	if type(issue.close_reason) == "string" and issue.close_reason ~= "" then
		table.insert(body_parts, issue.close_reason)
	end

	local repos, seen_repo = array({}), {}
	for _, pr in ipairs(issue.prs or {}) do
		if type(pr.repo) == "string" and pr.repo ~= "" and not seen_repo[pr.repo] then
			seen_repo[pr.repo] = true
			table.insert(repos, pr.repo)
		end
	end
	for _, gh in ipairs(issue.github_issues or {}) do
		if type(gh.repo) == "string" and gh.repo ~= "" and not seen_repo[gh.repo] then
			seen_repo[gh.repo] = true
			table.insert(repos, gh.repo)
		end
	end

	return {
		title = issue.title or "",
		body = table.concat(body_parts, "\n"),
		status = graph.shown(all, issue.id),
		labels = issues.copy_array(issue.labels),
		repos = repos,
		maker = issue.maker or "person",
	}
end

-- Lazily backfills the Tantivy `issues` index when it is empty or behind `store`'s rev.
local function ensure_search_indexed(store, all)
	local rev = tostring(store.get("rev") or 0)
	local marker = ISSUES_META.query("indexed", { filter = { rev = rev }, limit = 1 })
	if #marker > 0 then
		return
	end
	local docs = {}
	for id, issue in pairs(all) do
		table.insert(docs, { id = id, fields = issue_doc(all, issue) })
	end
	ISSUES_SEARCH.reindex(docs)
	ISSUES_META.upsert("marker", { state = "indexed", rev = rev })
end

-- Runs `f(store)` inside `heiko.store.transact`, fencing on `rev` and
-- rolling back `model` in place if a concurrent write forces a retry.
-- After commit succeeds, incrementally syncs touched/deleted issues to Tantivy.
local function run_tx(model, f)
	local before = model and heiko.values.copy(model) or nil
	local attempt = 0
	local touched, removed, prev_rev, all_after, rev_after
	local out = heiko.store.transact(function(store)
		attempt += 1
		if attempt > 1 and before ~= nil and model ~= nil then
			table.clear(model)
			for key, value in pairs(heiko.values.copy(before)) do
				model[key] = value
			end
		end
		touched, removed, all_after, rev_after = {}, {}, nil, nil
		prev_rev = store.get("rev")
		local tracked = setmetatable({
			put = function(key, value)
				key = tostring(key)
				if string.sub(key, 1, #ISSUE_PREFIX) == ISSUE_PREFIX then
					local id = string.sub(key, #ISSUE_PREFIX + 1)
					touched[id] = true
					removed[id] = nil
				end
				return store.put(key, value)
			end,
			delete = function(key)
				key = tostring(key)
				if string.sub(key, 1, #ISSUE_PREFIX) == ISSUE_PREFIX then
					local id = string.sub(key, #ISSUE_PREFIX + 1)
					removed[id] = true
					touched[id] = nil
				end
				return store.delete(key)
			end,
		}, { __index = store })
		local result = f(tracked)
		if next(touched) ~= nil or next(removed) ~= nil then
			all_after = issues.all(tracked)
			rev_after = tracked.get("rev")
		end
		return result
	end)
	if next(touched) ~= nil or next(removed) ~= nil then
		for id in pairs(removed) do
			ISSUES_SEARCH.delete(id)
		end
		local to_upsert = {}
		for id in pairs(touched) do
			if all_after[id] ~= nil then
				to_upsert[id] = true
				for _, dep_id in ipairs(graph.blocking(all_after, id)) do
					if all_after[dep_id] ~= nil then
						to_upsert[dep_id] = true
					end
				end
			end
		end
		for id in pairs(to_upsert) do
			ISSUES_SEARCH.upsert(id, issue_doc(all_after, all_after[id]))
		end
		if rev_after ~= nil then
			local synced = prev_rev == nil
				or #ISSUES_META.query("indexed", { filter = { rev = tostring(prev_rev) }, limit = 1 }) > 0
			if synced then
				ISSUES_META.upsert("marker", { state = "indexed", rev = tostring(rev_after) })
			end
		end
	end
	return out
end

-- Wraps a pure store hook `(input, model, env, store)` in `run_tx`.
local function atomic(f)
	return function(input, model, env)
		return run_tx(model, function(store)
			return f(input, model, env, store)
		end)
	end
end

-- What a run is told of the issues, as it starts.
local PROMPT = [[This project keeps persistent issues managed with the issue_* tools. A run started on an issue works on it from the start; issue_show (with no id) reads this run's issue, or says it has none. Use issue_open (with title and description, or with id to join an existing issue from issue_ready or issue_search) when tracking non-trivial code work, issue_check for criteria, issue_link_github to link external GitHub issues for pull requests, and issue_create to file out-of-scope follow-ups (ready issues start a run automatically, unless blocked or capped). Moves are confirmed by the person: propose them with issue_propose (in_review, done, or blocked), and use issue_dispatch to ask the person to start a ready issue in its own run.]]

-- One line of an issue, for the model.
local function brief(all, issue)
	local done, total = graph.checked(issue)
	local out = {
		id = issue.id,
		title = issue.title,
		type = issue.type,
		priority = "P" .. issue.priority,
		column = graph.shown(all, issue.id),
	}
	if total > 0 then
		out.criteria = done .. "/" .. total
	end
	if #(issue.runs or {}) > 0 then
		out.runs = issues.copy_array(issue.runs)
	end
	if #(issue.labels or {}) > 0 then
		out.labels = issue.labels
	end
	out.prs = issues.format_prs(issue.prs)
	out.github_issues = issues.format_github_issues(issue.github_issues)
	return out
end

local function briefs(all, ids)
	local out = array({})
	for _, id in ipairs(ids) do
		table.insert(out, brief(all, all[id]))
	end
	return out
end

-- An issue whole, with what it links to and what links to it, and the
-- move that waits for the person (`move`, from the store's moves).
local function whole(all, issue, move)
	local out = brief(all, issue)
	out.description = issue.description
	out.criteria = array({})
	for n, criterion in ipairs(issue.criteria or {}) do
		table.insert(out.criteria, { n = n, text = criterion.text, done = criterion.done })
	end
	out.links = array({})
	for _, link in ipairs(issue.links or {}) do
		table.insert(out.links, { kind = link.kind, id = link.id })
	end
	out.blocked_by = array(graph.blockers(all, issue.id))
	out.blocks = array(graph.blocking(all, issue.id))
	if issue.type == "epic" then
		local done, total = graph.progress(all, issue.id)
		out.children = array(graph.children(all, issue.id))
		out.progress = done .. "/" .. total
	end
	out.comments = array({})
	for _, comment in ipairs(issue.comments or {}) do
		table.insert(out.comments, { at = time.iso(comment.at), by = comment.by, text = comment.text })
	end
	out.ready = graph.is_ready(all, issue.id)
	out.blocked = issue.blocked
	out.close_reason = issue.close_reason
	out.maker = issue.maker or "person"
	out.made_in = issue.made_in
	if move ~= nil then
		out.proposed = { to = move.to, run = move.run, line = move.line }
	end
	return out
end

local function filter_of(args)
	local prio = opt(args.priority)
	return {
		label = opt(args.label),
		type = opt(args.type),
		priority = prio and issues.priority(prio) or nil,
	}
end

-- The fields of `id`'s issue an undo puts back: never its column, its
-- runs, its maker or its links.
local function snapshot(store, id)
	local issue = issues.all(store)[id]
	if issue == nil then
		return nil
	end
	return {
		id = issue.id,
		title = issue.title,
		description = issue.description,
		type = issue.type,
		priority = issue.priority,
		labels = issue.labels,
		criteria = issue.criteria,
	}
end

-- A change's answer: what the model reads, the line its step shows, and
-- what undoes it.
local function changed(store, issue, line, before)
	store.bump()
	return { issue = brief(issues.all(store), issue), line = line, undo = before and { restore = before } or nil }
end

-- What a new run on `issue` starts with.
local function opening(issue)
	local lines = { "Work on " .. issue.id .. ": " .. issue.title .. "." }
	if (issue.description or "") ~= "" then
		table.insert(lines, "")
		table.insert(lines, issue.description)
	end
	if #(issue.criteria or {}) > 0 then
		table.insert(lines, "")
		table.insert(lines, "Done when:")
		for _, criterion in ipairs(issue.criteria) do
			table.insert(lines, (criterion.done and "- [x] " or "- [ ] ") .. criterion.text)
		end
	end
	return table.concat(lines, "\n")
end

local STARTING = "starting/"

-- Starts a run on `id` (ADR 0075). heiko tells `run_started` of the new
-- run, which joins it to the issue and moves a Ready one to In
-- progress: nothing of that is done here. The key `starting/<id>` is
-- kept while the start is under way, committed BEFORE `cmd.chats.start`,
-- so two presses start one run and a `rev` that moves never asks for a
-- second; it is no run of the issue and shows nowhere. With
-- `opts.ready`, only an issue that is still ready is started.
local function start_chat(model, at, id, opts)
	opts = opts or {}
	local reserved = run_tx(model, function(store)
		local all = issues.all(store)
		local issue = issues.find(all, id)
		local shown = graph.shown(all, id)
		if shown == "done" then
			return { message = id .. " is done: nothing was started" }
		end
		if opts.ready and shown ~= "ready" then
			return { message = id .. " is in " .. graph.TITLES[shown] .. " now: nothing was started" }
		end
		if store.get(STARTING .. id) ~= nil then
			return { message = id .. " is being started in a run already" }
		end
		store.put(STARTING .. id, at)
		return { issue = issue }
	end)
	if reserved.message ~= nil then
		return reserved.message
	end
	local ok, started = pcall(heiko.await, heiko.cmd.chats.start({ text = opening(reserved.issue), issue = id }))
	run_tx(model, function(store)
		store.delete(STARTING .. id)
		store.bump()
	end)
	if not ok then
		return id .. " was not started: " .. tostring(started)
	end
	return "Started the run " .. started.run .. " on " .. id .. ".", started.run
end

-- Maximum depth of consecutive agent-filed (`issue_create`) ancestors
-- allowed to auto-start a new run, preventing infinite auto-start chains.
local MAX_AUTO_START_DEPTH = 2

-- Whether `issue` was filed by an agent for another run (`issue_create`)
-- rather than created by a person or opened in its own run (`issue_open`).
local function is_agent_filed(issue)
	if issue.maker ~= "agent" or issue.made_in == nil then
		return false
	end
	for _, run in ipairs(issue.runs or {}) do
		if run == issue.made_in then
			return false
		end
	end
	return true
end

-- Counts consecutive agent-filed (`issue_create`) hops leading back from
-- `origin_id` via `found_while` links (falling back to `made_in`'s issue).
-- A run with no issue, or working on a person-created or `issue_open`
-- issue, has depth 0.
local function auto_start_depth(all, origin_id)
	local depth = 0
	local seen = {}
	local cur = origin_id
	while cur ~= nil and not seen[cur] do
		seen[cur] = true
		local issue = all[cur]
		if issue == nil or not is_agent_filed(issue) then
			break
		end
		depth += 1
		local parents = graph.links(issue, "found_while")
		if #parents > 0 then
			cur = parents[1]
		elseif issue.made_in ~= nil then
			cur = issues.of_run(all, issue.made_in)
		else
			cur = nil
		end
	end
	return depth
end

-- Why a run with no issue has no move of its own to propose (ADR 0075).
local NO_ISSUE = "this run works on no issue: name the issue to move by its id, or open this run's with issue_open once its work changes code"

local function string_list(desc)
	return { type = "array", items = { type = "string" }, description = desc }
end

local PRIORITY = { type = "string", enum = { "P0", "P1", "P2", "P3", "P4" }, description = "P0 drop everything, to P4 some day; P2 by default." }
local TYPE = { type = "string", enum = { "bug", "feature", "task", "epic", "chore" } }
local ID = { type = "string", description = "The issue's id, such as is-4e1b." }

local function object(properties, required)
	return { type = "object", properties = properties, required = array(required or {}), additionalProperties = false }
end

-- A change's step: the issue's title, what the call did, and an undo.
local function change_step(input)
	local result = input.result
	return {
		subject = result.issue and result.issue.title or result.line,
		receipt = { ui.receipt.measure(result.line or "") },
		action = result.undo and ui.button("undo", "undo", result.undo, "ghost", nil, "small") or nil,
	}
end

-- The run's note of the issue `id`, if it has one. A run's notes
-- (`model.notes`, oldest first) are the issues it filed, each with what
-- the run did to it since and the calls that did it: each call a step
-- in the chat with the issue's id, the last with the undo.
local function note_of(model, id)
	for _, note in ipairs(model.notes or {}) do
		if note.id == id then
			return note
		end
	end
	return nil
end

-- Folds the call going on into the note of `issue`, when the run has
-- one: `said` joins what happened to it, and `undo` is what its undo
-- now undoes. Gives the note.
local function fold(model, env, issue, said, undo)
	local note = note_of(model, issue.id)
	if not note then
		return nil
	end
	note.title = issue.title
	if said and note.said[#note.said] ~= said then
		table.insert(note.said, said)
	end
	if undo then
		note.undo = undo
	end
	table.insert(note.calls, env.run.call)
	return note
end

-- How the calls about a noted issue draw (ADR 0060): each a step whose
-- receipt is the issue's id, `undone` after it on the last once undone,
-- and the undo at the end of the last one's line.
local function note_calls(note, calls)
	local undone = note.said[#note.said] == "undone"
	for at, call in ipairs(note.calls) do
		local last = at == #note.calls
		calls[call] = {
			receipt = { ui.receipt.measure((last and undone) and (note.id .. " · undone") or note.id) },
			-- Only the last call keeps an undo.
			action = (last and note.undo) and ui.button("undo", "undo", note.undo, "ghost", nil, "small") or false,
		}
	end
end

-- How the run's calls draw where issues has something to say: the calls
-- about an issue the run filed as steps with its id ([note_calls]).
local function folded(model)
	local calls = nil
	for _, note in ipairs(model.notes or {}) do
		calls = calls or {}
		note_calls(note, calls)
	end
	return calls
end

-- A read's step: how many issues it found, and them.
local function read_step(input)
	local result = input.result
	local found = result.issues or result.ready or result.blocked or {}
	if result.issue and not result.line then
		found = { result.issue }
	end
	if #found == 0 then
		return { receipt = { ui.receipt.measure("no issues") } }
	end
	local rows = {}
	for _, issue in ipairs(found) do
		table.insert(rows, { issue.id, issue.priority or "", issue.title, graph.TITLES[issue.column] or "" })
	end
	return {
		receipt = { ui.receipt.count(#found, "issue") },
		body = ui.form.tree(ui.table({ "Id", "P", "Title", "Column" }, rows), { folds = true }),
	}
end

-- `text` as a move's title: on one line, cut short.
local function headline(text)
	return heiko.text.cut(heiko.text.one_line(text), 120)
end

-- `names` as a sentence lists them: "a", "a and b", "a, b and c".
local listed = heiko.text.list

local tools = {
	issue_ready = {
		kind = "look",
		description = "The ready project issues: in Ready and waiting on nothing, sorted by priority then age. Ask before choosing work. With blocked, what waits on what instead.",
		parameters = object({
			label = { type = "string" },
			type = TYPE,
			priority = PRIORITY,
			blocked = { type = "boolean", description = "List what is blocked, and on what." },
		}),
		call = function(args, model, env, store)
			local all = issues.all(store)
			local filter = filter_of(args)
			if args.blocked then
				local out = array({})
				for _, id in ipairs(graph.blocked(all, filter)) do
					local one = brief(all, all[id])
					one.waits_on = array(graph.blockers(all, id))
					one.blocked = all[id].blocked
					table.insert(out, one)
				end
				return { blocked = out }
			end
			return { ready = briefs(all, graph.ready(all, filter)) }
		end,
		step = read_step,
	},
	issue_list = {
		kind = "look",
		description = "Project issues by column, label, type, priority or run; with tree, each epic's children under it.",
		parameters = object({
			column = { type = "string", enum = { "ready", "in_progress", "in_review", "blocked", "done" } },
			label = { type = "string" },
			type = TYPE,
			priority = PRIORITY,
			run = { type = "string", description = "A run that works on them, by its id." },
			tree = { type = "boolean" },
		}),
		call = function(args, model, env, store)
			local all = issues.all(store)
			local filter = filter_of(args)
			local column, run = opt(args.column), opt(args.run)
			local ids = {}
			for id, issue in pairs(all) do
				local of_run = run == nil
				for _, other in ipairs(issue.runs or {}) do
					of_run = of_run or other == run
				end
				if graph.matches(issue, filter) and (column == nil or graph.shown(all, id) == column) and of_run then
					table.insert(ids, id)
				end
			end
			graph.by_priority(all, ids)
			if not args.tree then
				return { issues = briefs(all, ids) }
			end
			local out = array({})
			for _, id in ipairs(ids) do
				if #graph.links(all[id], "parent") == 0 then
					local one = brief(all, all[id])
					if all[id].type == "epic" then
						one.children = briefs(all, graph.children(all, id))
					end
					table.insert(out, one)
				end
			end
			return { issues = out }
		end,
		step = read_step,
	},
	issue_show = {
		kind = "look",
		description = "One project issue whole: its description, criteria, links, what blocks it, its runs, its comments and the move that waits for the person. With no id, the issue this run works on, or that it has none yet.",
		parameters = object({ id = ID }),
		call = function(args, model, env, store)
			local all = issues.all(store)
			local id = opt(args.id) or issues.of_run(all, env.run.id)
			if id == nil then
				return { none = "this run works on no issue yet: open one with issue_open once its work turns to changing code" }
			end
			return { issue = whole(all, issues.find(all, id), issues.move_of(store, id)) }
		end,
		step = read_step,
		subject = "id",
	},
	issue_search = {
		kind = "search",
		description = "Full-text BM25 search across project issues (title, description, comments, labels, repos, and maker), optionally filtered by status.",
		parameters = object({
			query = { type = "string", description = "Keywords or phrase to search for." },
			status = {
				type = "string",
				enum = { "ready", "in_progress", "in_review", "blocked", "done" },
				description = "Optional column status to filter results by.",
			},
			limit = { type = "integer", description = "Maximum number of matching issues to return (default 20)." },
		}, { "query" }),
		call = function(args, model, env, store)
			local all = issues.all(store)
			if next(all) == nil then
				return { issues = array({}) }
			end
			ensure_search_indexed(store, all)
			local query = tostring(args.query or "")
			local limit = opt(args.limit)
			limit = (type(limit) == "number" and limit > 0) and math.min(math.floor(limit), 100) or 20
			local opts = { limit = limit }
			local status = opt(args.status)
			if type(status) == "string" and status ~= "" then
				opts.filter = { status = status }
			end
			local hits = ISSUES_SEARCH.query(query, opts)
			local out = array({})
			for _, hit in ipairs(hits) do
				local issue = all[hit.id]
				if issue ~= nil then
					local item = brief(all, issue)
					item.score = hit.score
					if hit.snippet ~= nil and hit.snippet ~= "" then
						item.snippet = hit.snippet
					end
					table.insert(out, item)
				end
			end
			return { issues = out }
		end,
		step = read_step,
		subject = "query",
	},
	issue_create = {
		kind = "change",
		description = "Files a new persistent project issue and automatically starts a run for it when it is ready (unless blocked or the auto-start depth cap is reached). What you find outside your issue goes here rather than into your work: it is found while the issue you work on. With blocked_by, it is born waiting on those issues and is not auto-started.",
		parameters = object({
			title = { type = "string" },
			description = { type = "string", description = "Markdown." },
			type = TYPE,
			priority = PRIORITY,
			labels = string_list("Labels, such as phone."),
			criteria = string_list("What done means, a line each."),
			parent = { type = "string", description = "The epic it is part of." },
			blocked_by = string_list("The ids of the issues it waits on."),
		}, { "title" }),
		call = function(args, model, env)
			local now = heiko.now(env)
			local created = run_tx(model, function(store)
				local all_before = issues.all(store)
				local origin = issues.of_run(all_before, env.run.id)
				local issue = issues.create(store, now, {
					title = args.title,
					description = args.description,
					type = args.type,
					priority = args.priority,
					labels = args.labels,
					criteria = args.criteria,
					parent = args.parent,
					blocked_by = args.blocked_by,
					found_while = origin,
				}, { maker = "agent", made_in = env.run.id })
				store.bump()
				local undo = { forget = issue.id }
				model.notes = model.notes or array({})
				table.insert(model.notes, { id = issue.id, title = issue.title, said = array({ "filed" }), calls = array({ env.run.call }), undo = undo })
				local all_after = issues.all(store)
				return {
					issue = brief(all_after, issue),
					id = issue.id,
					title = issue.title,
					undo = undo,
					ready = graph.is_ready(all_after, issue.id),
					depth = auto_start_depth(all_before, origin),
				}
			end)
			local line = "filed " .. created.id .. ": " .. created.title
			local out = {
				issue = created.issue,
				line = line,
				undo = created.undo,
			}
			if not created.ready then
				out.auto_start = "skipped: issue is blocked"
				out.line = line .. " (blocked; run not started)"
				return out
			end
			if created.depth >= MAX_AUTO_START_DEPTH then
				out.auto_start = "skipped: auto-start depth cap (" .. MAX_AUTO_START_DEPTH .. ") reached"
				out.line = line .. " (auto-start depth cap reached; run not started)"
				return out
			end
			local ok, message, run_id = pcall(start_chat, model, now, created.id, { ready = true })
			if ok and run_id ~= nil then
				out.run = run_id
				out.auto_start = message
				out.line = line .. " (started run " .. run_id .. ")"
			elseif ok then
				out.auto_start = message
			else
				out.auto_start = created.id .. " was not started: " .. tostring(message)
			end
			return out
		end,
		step = change_step,
		subject = "title",
	},
	issue_update = {
		kind = "change",
		description = "Changes an issue's title, description, type, priority, labels or criteria (replaced, unchecked). Its column is not a field: propose a move with issue_propose.",
		parameters = object({
			id = ID,
			title = { type = "string" },
			description = { type = "string" },
			type = TYPE,
			priority = PRIORITY,
			labels = string_list("Labels."),
			criteria = string_list("What done means, a line each."),
		}, { "id" }),
		call = function(args, model, env, store)
			local before = snapshot(store, args.id)
			local issue = issues.update(store, heiko.now(env), args)
			local line = issue.id .. " changed"
			if before and before.priority ~= issue.priority then
				line = issue.id .. ": P" .. before.priority .. " to P" .. issue.priority
			end
			local note = note_of(model, issue.id)
			if note then
				note.title = issue.title
			end
			return changed(store, issue, line, before)
		end,
		step = change_step,
		subject = "id",
	},
	issue_open = {
		kind = "change",
		description = "Opens this run's issue, once its work turns to changing code: the title names the work, the description says what you found (the root cause, and what you will change). It is yours, made in this run, In progress, with this run as its run. With id instead, this run joins that issue, when one there is fits the work. Investigating needs no issue; a run has one.",
		parameters = object({
			id = { type = "string", description = "An issue there is, to join instead of opening a new one." },
			title = { type = "string", description = "A short line that names the work." },
			description = { type = "string", description = "Markdown: what you found, and what you will change." },
			type = TYPE,
			priority = PRIORITY,
			labels = string_list("Labels, such as phone."),
			criteria = string_list("What done means, a line each."),
			parent = { type = "string", description = "The epic it is part of." },
		}),
		call = function(args, model, env, store)
			local joins = opt(args.id) ~= nil
			local issue = issues.open(store, heiko.now(env), env.run.id, args)
			store.bump()
			local line = (joins and "joined " or "opened ") .. issue.id .. ": " .. issue.title
			return { issue = brief(issues.all(store), issue), line = line }
		end,
		step = change_step,
		subject = "title",
	},
	issue_check = {
		kind = "change",
		description = "Checks one of an issue's done-when criteria, by its number from 1; done false unchecks it.",
		parameters = object({ id = ID, criterion = { type = "integer" }, done = { type = "boolean" } }, { "id", "criterion" }),
		call = function(args, model, env, store)
			local before = snapshot(store, args.id)
			local issue = issues.check(store, heiko.now(env), args.id, args.criterion, args.done)
			local verb = args.done == false and "unmet" or "met"
			return changed(store, issue, issue.id .. ": criterion " .. args.criterion .. " " .. verb, before)
		end,
		step = change_step,
		subject = "id",
	},
	issue_link = {
		kind = "change",
		description = "Links two issues (reads left-to-right as `id <kind> on`): blocks (id blocks on, so on waits for id), blocked_by (id is blocked by on, so id waits for on), parent (on is the epic over id), found_while (id was found while on was worked), related. A blocking link that closes a cycle is refused. remove takes a link away. A blocking link that would move an issue to Blocked, or out of it, is not made: it is proposed to the person, and made when they confirm.",
		parameters = object({
			id = ID,
			kind = { type = "string", enum = { "blocks", "blocked_by", "parent", "found_while", "related" } },
			on = { type = "string", description = "The other issue." },
			remove = { type = "boolean" },
		}, { "id", "kind", "on" }),
		call = function(args, model, env, store)
			local target, other, stored_kind = args.id, args.on, args.kind
			if args.kind == "blocks" then
				target, other = args.on, args.id
			elseif args.kind == "blocked_by" then
				stored_kind = "blocks"
			end
			local remove = args.remove == true
			local all = issues.all(store)
			local to = graph.KINDS[stored_kind] and issues.link_moves(all, target, stored_kind, other, remove) or nil
			if to ~= nil then
				-- The link would change the column `target` shows in: the
				-- person's to confirm.
				local move, why = issues.propose(store, heiko.now(env), {
					issue = target,
					to = to,
					run = env.run.id,
					on = other,
					unlink = remove,
					title = (remove and "No longer waits on " or "Waits on ") .. other .. ": " .. headline(all[other].title),
					line = "Move " .. target .. " to " .. graph.TITLES[to] .. "?",
				})
				if move == nil then
					return { issue = brief(all, all[target]), line = why }
				end
				store.bump()
				return {
					issue = brief(all, all[target]),
					line = "asked to move " .. target .. " to " .. graph.TITLES[to] .. ": the link is made when the person confirms",
					move = move.id,
				}
			end
			local issue = issues.link(store, heiko.now(env), target, stored_kind, other, remove)
			local line
			if remove then
				line = args.id .. ": no longer " .. args.kind .. " " .. args.on
			elseif args.kind == "blocks" then
				line = args.id .. " blocks " .. args.on
			elseif args.kind == "blocked_by" then
				line = args.on .. " blocks " .. args.id
			else
				line = args.id .. " " .. args.kind .. " " .. args.on
			end
			return changed(store, issue, line)
		end,
		step = change_step,
		subject = "id",
	},
	issue_comment = {
		kind = "change",
		description = "Adds a comment to an issue.",
		parameters = object({ id = ID, text = { type = "string" } }, { "id", "text" }),
		call = function(args, model, env, store)
			local issue = issues.comment(store, heiko.now(env), args.id, args.text, env.run.id)
			return changed(store, issue, "commented on " .. issue.id)
		end,
		step = change_step,
		subject = "id",
	},
	issue_link_github = {
		kind = "change",
		description = "Links or unlinks an external GitHub issue (owner/repo#number) on a project issue so opened pull requests inject `Closes owner/repo#number` automatically. With no id, links on the issue this run works on.",
		parameters = object({
			id = ID,
			repo = { type = "string", description = "GitHub repository full name, such as owner/repo." },
			number = { type = "integer", description = "GitHub issue number." },
			title = { type = "string", description = "Optional GitHub issue title." },
			url = { type = "string", description = "Optional GitHub issue URL." },
			remove = { type = "boolean", description = "Unlink instead of linking." },
		}, { "repo", "number" }),
		call = function(args, model, env, store)
			local all = issues.all(store)
			local id = opt(args.id) or issues.of_run(all, env.run.id)
			if id == nil then
				error("this run works on no issue: name one by its id", 0)
			end
			local issue, repo, number = issues.link_github(store, heiko.now(env), {
				id = id,
				repo = args.repo,
				number = args.number,
				title = args.title,
				url = args.url,
				remove = args.remove,
			})
			local verb = args.remove == true and "unlinked " or "linked "
			return changed(store, issue, issue.id .. ": " .. verb .. repo .. "#" .. number)
		end,
		step = change_step,
		subject = "repo",
	},
	issue_propose = {
		kind = "change",
		description = "Proposes a move of an issue to another column; nothing moves until the person confirms it. in_review: the work is ready for review / pull requests. done: with the reason, which is kept with it (an epic once its children are done). blocked: the reason is what it waits on, an issue's id or what outside heiko. With no id, the issue this run works on. One move waits an issue: a new one takes its place.",
		parameters = object({
			id = ID,
			to = { type = "string", enum = { "in_review", "done", "blocked" } },
			reason = { type = "string", description = "Why it is done; what a blocked one waits on; for in_review, what is ready." },
		}, { "to" }),
		call = function(args, model, env, store)
			local all = issues.all(store)
			local id = opt(args.id) or issues.of_run(all, env.run.id)
			if id == nil then
				error(NO_ISSUE, 0)
			end
			local issue = issues.find(all, id)
			local to = args.to
			local reason = opt(args.reason)
			reason = type(reason) == "string" and heiko.text.trim(reason) or ""
			local ask = { issue = id, to = to, run = env.run.id, line = "Move " .. id .. " to " .. tostring(graph.TITLES[to]) .. "?" }
			if to == "in_review" then
				ask.title = reason ~= "" and headline(reason) or "Ready for review"
			elseif to == "done" then
				if reason == "" then
					error("say why " .. id .. " is done: the reason is kept with it", 0)
				end
				ask.reason = reason
				ask.title = headline(reason)
			elseif to == "blocked" then
				if reason == "" then
					error("say what " .. id .. " waits on: an issue's id, or what outside heiko", 0)
				end
				if all[reason] ~= nil then
					ask.on = reason
					ask.title = "Waits on " .. reason .. ": " .. headline(all[reason].title)
				else
					ask.blocked = reason
					ask.title = "Waits on " .. headline(reason)
				end
			else
				error("a run proposes a move to in_review, done or blocked, not " .. tostring(to), 0)
			end
			local move, why = issues.propose(store, heiko.now(env), ask)
			if move == nil then
				return { issue = brief(all, issue), line = why }
			end
			store.bump()
			fold(model, env, issue, "asked to move to " .. graph.TITLES[to])
			return { issue = brief(all, issue), line = "asked to move " .. id .. " to " .. graph.TITLES[to], move = move.id }
		end,
		step = change_step,
		subject = "id",
	},
	issue_dispatch = {
		kind = "people",
		description = "Asks the person to start a run of its own on a ready issue. It is the one thing you cannot do alone: the person allows it, or says why not.",
		parameters = object({ id = ID }, { "id" }),
		model_only = true,
		call = function(args, model, env, store)
			local all = issues.all(store)
			local issue = issues.find(all, args.id)
			local shown = graph.shown(all, issue.id)
			if shown ~= "ready" then
				error(issue.id .. " is in " .. graph.TITLES[shown] .. ": only a ready issue is started", 0)
			end
			local answer = heiko.await(heiko.cmd.allow({
				title = "Start a run on " .. issue.id,
				text = "**" .. heiko.text.escape_rich(issue.title) .. "**, in a new run.",
			}))
			if not answer.allowed then
				if answer.reason ~= nil and answer.reason ~= "" then
					return "The person did not allow it: " .. answer.reason
				end
				return "The person did not allow it."
			end
			-- The store is read again after the person: the issue may have
			-- moved, or been started, meanwhile.
			local message = start_chat(model, heiko.now(env), issue.id, { ready = true })
			return message
		end,
		subject = "id",
	},
}

local actions = {
	-- The person's "Save for later": a new Ready issue of theirs, with no
	-- run, from what they wrote.
	save = function(args, model, env, store)
		local title, description = issues.split(args.text)
		if title == nil then
			error("say what the issue is", 0)
		end
		issues.create(store, heiko.now(env), { title = title, description = description })
		store.bump()
	end,
	-- The person confirms a move a run proposed: the one way, but a run
	-- starting, that an issue changes its column.
	confirm = function(args, model, env, store)
		if issues.confirm(store, heiko.now(env), args.move) ~= nil then
			store.bump()
		end
	end,
	-- The person refuses it: the move goes, the issue stays.
	refuse = function(args, model, env, store)
		if issues.refuse(store, heiko.now(env), args.move) ~= nil then
			store.bump()
		end
	end,
	-- The person edits an issue with no run (ADR 0079): its title,
	-- description, priority, type or labels. Its column is not a field:
	-- `triage` moves it.
	edit = function(args, model, env, store)
		local id = opt(args.issue) or opt(args.id)
		issues.update(store, heiko.now(env), {
			id = id,
			title = args.title,
			description = args.description,
			priority = args.priority,
			type = args.type,
			labels = args.labels,
		})
		store.bump()
	end,
	-- The person moves an issue by hand, with no run (ADR 0079): to
	-- Ready, Blocked or Done, as its page offers. A move a run proposed
	-- for it is answered by this one.
	triage = function(args, model, env, store)
		issues.triage(store, heiko.now(env), opt(args.issue) or opt(args.id), args.to, args.reason)
		store.bump()
	end,
	-- The person starts a run on an issue. Runs outside `atomic`: it
	-- asks heiko for the run.
	start = function(args, model, env)
		local message = start_chat(model, heiko.now(env), args.issue)
		return message
	end,
	-- Undoes a change a run's card shows: an issue it filed is forgotten;
	-- one it changed gets its fields back, never its column or its runs.
	undo = function(args, model, env, store)
		local was = args.restore
		if args.forget then
			issues.delete(store, heiko.now(env), args.forget)
		elseif was then
			issues.restore(store, heiko.now(env), was)
		end
		-- The issue's note says so, and has nothing more to undo.
		local note = note_of(model, args.forget or (was and was.id))
		if note then
			note.undo = nil
			table.insert(note.said, "undone")
			if was then
				note.title = was.title
			end
		end
		store.bump()
	end,
	-- Beads' JSONL the person pasted, into this project.
	import = function(args, model, env, store)
		local n = issues.import(store, heiko.now(env), beads.import(args.text or ""))
		store.bump()
		return "Imported " .. heiko.count.plural(n, "issue") .. "."
	end,
	-- Links or removes an external GitHub issue (`owner/repo#number`) on an issue.
	link_github = function(args, model, env, store)
		local id = opt(args.issue) or opt(args.id) or (args.params and opt(args.params.issue))
		if not id then
			error("name the issue to link", 0)
		end
		issues.link_github(store, heiko.now(env), {
			id = id,
			ref = args.ref or args.text,
			repo = args.repo,
			number = args.number,
			title = args.title,
			url = args.url,
			remove = args.remove,
		})
		store.bump()
	end,
}

-- What the band shows of the issue the run works on, kept in the model
-- as a hook leaves the store: the view draws from it, and waits on
-- nothing.
local function refresh(model, env)
	local run = env.run and env.run.id
	if run == nil or model == nil then
		return
	end
	local all = issues.all(heiko.store)
	local id = issues.of_run(all, run)
	if not id then
		model.band = nil
		return
	end
	local issue = all[id]
	local found = array(graph.incoming(all, id, "found_while"))
	local ready = graph.ready(all)
	local next = array({})
	for n = 1, math.min(3, #ready) do
		table.insert(next, ready[n])
	end
	local criteria = array({})
	for _, criterion in ipairs(issue.criteria or {}) do
		table.insert(criteria, { text = criterion.text, done = criterion.done == true })
	end
	local prs = array({})
	for _, pr in ipairs(issue.prs or {}) do
		table.insert(prs, pr.repo .. "#" .. pr.number .. " (" .. (pr.state or "open") .. ")")
	end
	model.band = {
		id = id,
		title = issue.title,
		criteria = criteria,
		prs = prs,
		found = found,
		next = next,
	}
end

-- `f` as a hook that leaves the band's issue as the store has it.
local function refreshing(f, direct)
	local whole = direct
			and function(input, model, env)
				return f(input, model, env, heiko.store)
			end
		or atomic(f)
	return function(input, model, env)
		local out = whole(input, model, env)
		-- What it wrote goes in as this reads: the step ends here.
		refresh(model, env)
		return out
	end
end

-- The band over the composer, open until the person folds it: the issue
-- the run works on, with its criteria, issues found while working it,
-- and next ready issues.
local function band(model)
	local on = model.band
	if not on then
		return nil, nil
	end
	local id = on.id
	local done, total = graph.checked(on)
	local lead = { ui.toned(id, "good", true), ui.text(on.title) }
	if total > 0 then
		table.insert(lead, ui.toned(done .. "/" .. total, "neutral", true))
	end
	local lines = {}
	for _, criterion in ipairs(on.criteria) do
		table.insert(lines, ui.row({ check(criterion.done), ui.toned(criterion.text, criterion.done and "good" or "neutral") }))
	end
	if #(on.prs or {}) > 0 then
		table.insert(lines, ui.mono("prs: " .. table.concat(on.prs, ", ")))
	end
	if #on.found > 0 then
		table.insert(lines, ui.mono("found: " .. table.concat(on.found, ", ")))
	end
	if #on.next > 0 then
		table.insert(lines, ui.mono("next ready: " .. table.concat(on.next, ", ")))
	end
	if #lines == 0 then
		return ui.row(lead), id
	end
	return ui.section("issues-band", "", lines, { small = true, open = true, lead = lead }), id
end

-- The tools and actions that ask heiko for something, so run outside a transaction.
local EXTERNAL_TOOLS = { issue_create = true }
local EXTERNAL_ACTIONS = { start = true }

for name, tool in pairs(tools) do
	tool.call = refreshing(tool.call, tool.kind ~= "change" or EXTERNAL_TOOLS[name] == true)
end
for name, action in pairs(actions) do
	actions[name] = refreshing(action, EXTERNAL_ACTIONS[name] == true)
end

return heiko.plugin({
	uses = { store = true, chats = true, search = true },
	services = {
		issues = {
			records = { prefix = "issue/" },
			queries = { graph = graph.project },
		},
		issue_edit = {
			records = { prefix = "issue/" },
			queries = { read = heiko.records.record },
			commands = { edit = heiko.records.transaction("issue_edit") },
		},
	},
	tools = tools,
	actions = actions,
	pages = { board = views.board_page },
	project_nav = { label = "Issues", page = "board", icon = "list" },
	project_data = function(_, model, env)
		local ok, all = pcall(issues.all, heiko.store)
		if not ok then
			return {}
		end
		local ready = graph.ready(all)
		return {
			rev = heiko.store.get("rev") or 0,
			ready = #ready,
			-- The count beside Issues: what is ready to pick up. That they
			-- are ready, and each proposed move, heiko puts in the inbox
			-- from the book (ADR 0075).
			nav = { detail = tostring(#ready) },
			issues = issues.book(heiko.store, heiko.now(env)),
		}
	end,
	start = function(plan, model, env)
		refresh(model, env)
		-- The same words every turn, so the prompt's prefix stays cached:
		-- whether the run has an issue yet changes as it works. The run
		-- reads its issue from issue_show, with no id.
		return heiko.start({ instructions = PROMPT })
	end,
	-- What another run or the person changed shows in the band by the
	-- next turn.
	turn_end = function(_, model, env)
		refresh(model, env)
	end,
	-- A run started, in its project (ADR 0075): it joins the issue it
	-- names, or its parent's, or none. heiko asks again as each of a
	-- run's steps ends while it has none: the answer is then the issue
	-- its agent opened, or still none. Gives the issue's id.
	run_started = refreshing(function(input, model, env, store)
		local all = issues.all(store)
		local had = issues.of_run(all, input.run)
		local id = issues.started(store, heiko.now(env), input)
		if had == nil and id ~= nil then
			store.bump()
		end
		return id
	end),
	-- A run landed or updated its PR set, in its project (ADR 0077). A
	-- run with no issue proposes nothing.
	run_landed = refreshing(function(input, model, env, store)
		if issues.landed(store, heiko.now(env), input, listed) then
			store.bump()
		end
		return nil
	end),
	-- A run that ended by itself with its issue In progress proposes In
	-- review, with its last words; one with no issue proposes nothing. It
	-- moves nothing, and lets nothing go:
	-- the run stays one of its issue's.
	run_end = refreshing(function(run, model, env, store)
		if run.stop ~= "Stop" then
			return nil
		end
		local all = issues.all(store)
		local id = issues.of_run(all, env.run.id)
		if id == nil or all[id].column ~= "in_progress" then
			return nil
		end
		local said = type(run.text) == "string" and headline(run.text) or ""
		local move = issues.propose(store, heiko.now(env), {
			issue = id,
			to = "in_review",
			run = env.run.id,
			title = "Ready for review",
			line = said ~= "" and said or ("Move " .. id .. " to In review?"),
		})
		if move ~= nil then
			store.bump()
		end
		return nil
	end),
	-- As heiko starts: no run is being started any more. Nothing moves:
	-- a run cut off is still one of its issue's.
	recover = atomic(function(input, model, env, store)
		local any = false
		for _, kept in ipairs(store.list(STARTING)) do
			store.delete(kept.key)
			any = true
		end
		if any then
			store.bump()
		end
	end),
	view = function(model, env)
		local drawn, id = band(model)
		return { band = drawn, row = id and { line = id } or nil, calls = folded(model) }
	end,
})
