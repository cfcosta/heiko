-- heiko-todo (ADR 0048): issues a repository keeps for its runs, like
-- beads, and each run's own steps. Runs have beads' whole tool set; a
-- claim is a run's and ends with it; the person works the issues on a
-- board, a list or a graph of each repository, on the computer or a
-- phone.
local heiko = require("heiko")
local ui = heiko.ui
local steps = require("steps")
local graph = require("graph")
local issues = require("issues")
local beads = require("beads")
local time = require("time")
local tx = require("tx")
local views = require("views")

local STORE = tx.STORE
local bump = tx.bump
local atomic = tx.atomic
local run_tx = tx.run_tx
local opt = heiko.values.opt
local check = views.check

-- What a run is told of the issues, as it starts.
local PROMPT = [[This repository keeps issues for its runs, with the todo_* tools. Before choosing what to work on, ask todo_ready; claim the issue you work on with todo_claim, and check its "done when" criteria as you meet them. When you find work outside the issue, file it with todo_create rather than drift into it. Close what you finish with todo_close and the reason; what you leave open goes back for the next run when yours ends. Keep your own plan with todo_steps. To hand an issue to another chat, ask with todo_dispatch: the person allows it.]]

local function store_of()
	return STORE
end

-- One line of an issue, for the model.
local function brief(issue)
	local done, all = graph.checked(issue)
	local out = {
		id = issue.id,
		title = issue.title,
		type = issue.type,
		priority = "P" .. issue.priority,
		status = issue.status,
	}
	if all > 0 then
		out.criteria = done .. "/" .. all
	end
	if issue.claim then
		out.claim = issue.claim
	end
	if #(issue.labels or {}) > 0 then
		out.labels = issue.labels
	end
	return out
end

local function briefs(all, ids)
	local out = array({})
	for _, id in ipairs(ids) do
		table.insert(out, brief(all[id]))
	end
	return out
end

-- An issue whole, with what it links to and what links to it.
local function whole(all, issue, at)
	local out = brief(issue)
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
	out.ready = graph.is_ready(all, issue.id, at)
	out.blocked = issue.blocked
	out.close_reason = issue.close_reason
	if issue.defer_until then
		out.defer_until = time.iso(issue.defer_until)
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

-- The issue the run holds, the first of them.
local function held(store, run)
	return issues.held_by(store, run)[1]
end

-- A change's answer: what the model reads, the line its step shows, and
-- what undoes it.
local function changed(store, issue, line, before)
	bump(store)
	return { issue = brief(issue), line = line, undo = before and { restore = before } or nil }
end

local function snapshot(store, id)
	return issues.all(store)[id]
end

-- What a new chat on `issue` starts with.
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
	table.insert(lines, "")
	table.insert(lines, "It is claimed for this chat; close it with todo_close when it is done.")
	return table.concat(lines, "\n")
end

-- Starts a chat on `id` with it claimed: commits `"starting"` atomically
-- BEFORE calling `cmd.chats.start` so concurrent callers cannot both start a
-- chat and a concurrent `rev` change never retries `cmd.chats.start`.
-- Optional `opts` accepts `{ release_run = run_id, expect_column = col }`.
local function start_chat(model, at, id, opts)
	opts = opts or {}
	local reserved = run_tx(model, function(store)
		local all = issues.all(store)
		local issue = issues.find(all, id)
		if opts.expect_column ~= nil then
			local now_in = views.column_of(all, id, at)
			if now_in ~= opts.expect_column then
				error(id .. " is in " .. (now_in or "no column") .. " now: it moved elsewhere first", 0)
			end
			if now_in == "in_progress" then
				return { noop = true }
			end
		end
		if issue.claim == "starting" then
			return { message = id .. " is being started in a chat already" }
		end
		if issue.claim and issue.claim ~= opts.release_run then
			return { message = id .. " is held by the run " .. issue.claim }
		end
		if issue.claim == opts.release_run and opts.release_run ~= nil then
			issues.let_go(store, at, id, opts.release_run, nil)
			issue = issues.find(issues.all(store), id)
		end
		if issue.status == "closed" then
			issues.reopen(store, at, id)
			issue = issues.find(issues.all(store), id)
		end
		issues.claim(store, at, id, "starting")
		bump(store)
		return { issue = issue }
	end)
	if reserved.noop then
		return nil
	end
	if reserved.message ~= nil then
		return reserved.message
	end
	local ok, started = pcall(heiko.await, heiko.cmd.chats.start({ text = opening(reserved.issue) }))
	if not ok then
		run_tx(model, function(store)
			local cur = issues.all(store)[id]
			if cur and cur.claim == "starting" then
				issues.let_go(store, at, id, "starting", nil)
				bump(store)
			end
		end)
		return id .. " was not started: " .. tostring(started)
	end
	run_tx(model, function(store)
		local cur = issues.all(store)[id]
		if cur and cur.claim == "starting" then
			issues.let_go(store, at, id, "starting", nil)
		end
		issues.claim(store, at, id, started.run)
		bump(store)
	end)
	return "Started the chat " .. started.run .. " on " .. id .. ", which holds it."
end

-- The step at `at` of the run's, done and naming `id`.
local function promote(state, at, id)
	local list = state.steps or {}
	local step = list[tonumber(at) or 0]
	if step then
		step.status = "done"
		step.issue = id
	end
end

local function string_list(desc)
	return { type = "array", items = { type = "string" }, description = desc }
end

local PRIORITY = { type = "string", enum = { "P0", "P1", "P2", "P3", "P4" }, description = "P0 drop everything, to P4 some day; P2 by default." }
local TYPE = { type = "string", enum = { "bug", "feature", "task", "epic", "chore" } }
local ID = { type = "string", description = "The issue's id, such as td-4e1b." }

local function object(properties, required)
	return { type = "object", properties = properties, required = array(required or {}), additionalProperties = false }
end

-- A change's step: the issue's title, what the call did, and an undo.
local function change_step(input)
	local result = input.result
	return {
		subject = result.issue and result.issue.title or result.line,
		receipt = { ui.receipt.measure(result.line or "") },
		action = result.undo and ui.button("undo", "undo", result.undo, "secondary") or nil,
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
			action = (last and note.undo) and ui.button("undo", "undo", note.undo, "secondary") or false,
		}
	end
end

-- The line a list of steps leaves in the chat once all are done: how
-- many, a square for each, and the steps behind it.
local function finished_line(call, list)
	local inks, lines = {}, {}
	for _, step in ipairs(list) do
		table.insert(inks, "good")
		local line = step.issue and (step.text .. " → " .. step.issue) or step.text
		table.insert(lines, ui.row({ ui.square("✓", "filled", "good"), ui.toned(line, "neutral") }))
	end
	local count = heiko.count.plural(#list, "step")
	return ui.section("steps-" .. call, "", lines, { small = true, lead = { ui.toned(count, "good", true), ui.pips(inks) } })
end

-- How the run's calls draw where todo has something to say: the calls
-- about an issue the run filed as steps with its id ([note_calls]). A
-- call that set the run's steps draws nothing: they are over the
-- composer while any is left, and the call that finished a list is the
-- line it leaves.
local function folded(model)
	local calls = nil
	for _, note in ipairs(model.notes or {}) do
		calls = calls or {}
		note_calls(note, calls)
	end
	for _, call in ipairs(model.step_calls or {}) do
		calls = calls or {}
		calls[call] = { line = false }
	end
	for _, done in ipairs(model.finished or {}) do
		if calls and calls[done.call] then
			calls[done.call].body = finished_line(done.call, done.steps)
		end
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
		table.insert(rows, { issue.id, issue.priority or "", issue.title or "", issue.status or "" })
	end
	return {
		receipt = { ui.receipt.count(#found, "issue") },
		body = ui.form.tree(ui.table({ "Id", "P", "Title", "Status" }, rows), { folds = true }),
	}
end

local tools = {
	todo_ready = {
		kind = "look",
		description = "The ready issues: open, not deferred, blocked by nothing open, sorted by priority then age. Ask before choosing work. With blocked, what waits on what instead.",
		parameters = object({
			label = { type = "string" },
			type = TYPE,
			priority = PRIORITY,
			blocked = { type = "boolean", description = "List what is blocked, and on what." },
		}),
		call = function(args, model, env)
			local all = issues.all(store_of())
			local filter = filter_of(args)
			if args.blocked then
				local out = array({})
				for _, id in ipairs(graph.blocked(all, heiko.now(env), filter)) do
					local one = brief(all[id])
					one.waits_on = array(graph.blockers(all, id))
					one.blocked = all[id].blocked
					table.insert(out, one)
				end
				return { blocked = out }
			end
			return { ready = briefs(all, graph.ready(all, heiko.now(env), filter)) }
		end,
		step = read_step,
	},
	todo_list = {
		kind = "look",
		description = "Issues by status, label, type, priority or claim; with tree, each epic's children under it.",
		parameters = object({
			status = { type = "string", enum = { "open", "in_progress", "blocked", "deferred", "closed" } },
			label = { type = "string" },
			type = TYPE,
			priority = PRIORITY,
			claim = { type = "string", description = "The run that holds them." },
			tree = { type = "boolean" },
		}),
		call = function(args, model, env)
			local all = issues.all(store_of())
			local filter = filter_of(args)
			local ids = {}
			for id, issue in pairs(all) do
				if
					graph.matches(issue, filter)
					and (args.status == nil or issue.status == args.status)
					and (args.claim == nil or issue.claim == args.claim)
				then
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
					local one = brief(all[id])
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
	todo_show = {
		kind = "look",
		description = "One issue whole: its description, criteria, links, what blocks it and its comments.",
		parameters = object({ id = ID }, { "id" }),
		call = function(args, model, env)
			local all = issues.all(store_of())
			return { issue = whole(all, issues.find(all, args.id), heiko.now(env)) }
		end,
		step = read_step,
		subject = "id",
	},
	todo_search = {
		kind = "search",
		description = "Issues whose title, description or comments hold the text, any case.",
		parameters = object({ text = { type = "string" } }, { "text" }),
		call = function(args, model, env)
			local all = issues.all(store_of())
			return { issues = briefs(all, issues.search(all, args.text)) }
		end,
		step = read_step,
		subject = "text",
	},
	todo_create = {
		kind = "change",
		description = "Files a new issue. What you find outside your issue goes here rather than into your work: it is found while the issue you hold. Give the step it comes from, when it is one of yours, and the step is done, naming it.",
		parameters = object({
			title = { type = "string" },
			description = { type = "string", description = "Markdown." },
			type = TYPE,
			priority = PRIORITY,
			labels = string_list("Labels, such as phone."),
			criteria = string_list("What done means, a line each."),
			parent = { type = "string", description = "The epic it is part of." },
			step = { type = "integer", description = "Your step it comes from, from 1." },
		}, { "title" }),
		call = function(args, model, env)
			local store = store_of()
			local args2 = table.clone(args)
			args2.found_while = held(store, env.run.id)
			local issue = issues.create(store, heiko.now(env), args2)
			if args.step then
				promote(model, args.step, issue.id)
			end
			bump(store)
			local undo = { forget = issue.id }
			model.notes = model.notes or array({})
			table.insert(model.notes, { id = issue.id, title = issue.title, said = array({ "filed" }), calls = array({ env.run.call }), undo = undo })
			return { issue = brief(issue), line = "filed " .. issue.id .. ": " .. issue.title, undo = undo }
		end,
		step = change_step,
		subject = "title",
	},
	todo_update = {
		kind = "change",
		description = "Changes an issue's title, description, type, priority, labels, criteria (replaced, unchecked) or status. A blocked status says what outside heiko it waits on; to wait on an issue, link it.",
		parameters = object({
			id = ID,
			title = { type = "string" },
			description = { type = "string" },
			type = TYPE,
			priority = PRIORITY,
			labels = string_list("Labels."),
			criteria = string_list("What done means, a line each."),
			status = { type = "string", enum = { "open", "in_progress", "blocked", "deferred" } },
			blocked = { type = "string", description = "With status blocked: what it waits on." },
		}, { "id" }),
		call = function(args, model, env)
			local store = store_of()
			local before = snapshot(store, args.id)
			local issue = issues.update(store, heiko.now(env), args)
			local line = issue.id .. " changed"
			if before and before.priority ~= issue.priority then
				line = issue.id .. ": P" .. before.priority .. " to P" .. issue.priority
			elseif before and before.status ~= issue.status then
				line = issue.id .. ": " .. before.status .. " to " .. issue.status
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
	todo_claim = {
		kind = "change",
		description = "Claims an issue for this run: it goes in progress, yours until it is closed or your run ends. Refused when another run holds it.",
		parameters = object({ id = ID }, { "id" }),
		call = function(args, model, env)
			local store = store_of()
			local issue = issues.claim(store, heiko.now(env), args.id, env.run.id)
			model.issue = issue.id
			local note = fold(model, env, issue, "claimed by this run")
			if note then
				note.claimed = true
			end
			bump(store)
			return { issue = brief(issue), line = "claimed " .. issue.id }
		end,
		step = change_step,
		subject = "id",
	},
	todo_check = {
		kind = "change",
		description = "Checks one of an issue's done-when criteria, by its number from 1; done false unchecks it.",
		parameters = object({ id = ID, criterion = { type = "integer" }, done = { type = "boolean" } }, { "id", "criterion" }),
		call = function(args, model, env)
			local store = store_of()
			local before = snapshot(store, args.id)
			local issue = issues.check(store, heiko.now(env), args.id, args.criterion, args.done)
			local verb = args.done == false and "unmet" or "met"
			return changed(store, issue, issue.id .. ": criterion " .. args.criterion .. " " .. verb, before)
		end,
		step = change_step,
		subject = "id",
	},
	todo_link = {
		kind = "change",
		description = "Links an issue: blocks (on blocks id, which waits for it), parent (on is the epic over id), found_while (id was found while on was worked), related. A blocks link that closes a cycle is refused. remove takes a link away.",
		parameters = object({
			id = ID,
			kind = { type = "string", enum = { "blocks", "parent", "found_while", "related" } },
			on = { type = "string", description = "The other issue." },
			remove = { type = "boolean" },
		}, { "id", "kind", "on" }),
		call = function(args, model, env)
			local store = store_of()
			local before = snapshot(store, args.id)
			local issue = issues.link(store, heiko.now(env), args.id, args.kind, args.on, args.remove)
			local line = args.remove and (args.id .. ": no longer " .. args.kind .. " " .. args.on)
				or (args.kind == "blocks" and (args.on .. " blocks " .. args.id) or (args.id .. " " .. args.kind .. " " .. args.on))
			return changed(store, issue, line, before)
		end,
		step = change_step,
		subject = "id",
	},
	todo_comment = {
		kind = "change",
		description = "Adds a comment to an issue.",
		parameters = object({ id = ID, text = { type = "string" } }, { "id", "text" }),
		call = function(args, model, env)
			local store = store_of()
			local issue = issues.comment(store, heiko.now(env), args.id, args.text, env.run.id)
			bump(store)
			return { issue = brief(issue), line = "commented on " .. issue.id }
		end,
		step = change_step,
		subject = "id",
	},
	todo_close = {
		kind = "change",
		description = "Closes an issue with the reason; with reopen, opens a closed one again. Closing with criteria unmet is allowed, but the reason says why. An epic closes once its children have.",
		parameters = object({ id = ID, reason = { type = "string" }, reopen = { type = "boolean" } }, { "id" }),
		call = function(args, model, env)
			local store = store_of()
			local before = snapshot(store, args.id)
			if args.reopen then
				local result = changed(store, issues.reopen(store, heiko.now(env), args.id), "reopened " .. args.id, before)
				local note = fold(model, env, result.issue, "reopened", result.undo)
				if note then
					note.closed = nil
				end
				return result
			end
			local issue = issues.close(store, heiko.now(env), args.id, args.reason)
			local done, all = graph.checked(issue)
			local line = "closed " .. issue.id
			if done < all then
				line = line .. ", " .. (all - done) .. " criteria unmet"
			end
			local result = changed(store, issue, line, before)
			local note = fold(model, env, issue, "closed", result.undo)
			if note then
				note.closed = true
			end
			return result
		end,
		step = change_step,
		subject = "id",
	},
	todo_defer = {
		kind = "change",
		description = "Defers an issue, until a date (2026-11-10) when given: it is not ready until then.",
		parameters = object({ id = ID, ["until"] = { type = "string" } }, { "id" }),
		call = function(args, model, env)
			local store = store_of()
			local before = snapshot(store, args.id)
			local issue = issues.defer(store, heiko.now(env), args.id, args["until"])
			local line = "deferred " .. issue.id .. (issue.defer_until and (" until " .. string.sub(time.iso(issue.defer_until), 1, 10)) or "")
			local result = changed(store, issue, line, before)
			fold(model, env, issue, "deferred", result.undo)
			return result
		end,
		step = change_step,
		subject = "id",
	},
	todo_dispatch = {
		kind = "people",
		external = true,
		description = "Asks the person to start a chat on an issue, with it claimed, or to send it to a chat that exists (to, its run id). It is the one thing you cannot do alone: the person allows it, or says why not.",
		parameters = object({ id = ID, to = { type = "string", description = "The chat's run id; none starts a new chat." } }, { "id" }),
		call = function(args, model, env)
			local to = opt(args.to)
			local issue = issues.find(issues.all(STORE), args.id)
			if issue.claim and issue.claim ~= env.run.id then
				error(issue.id .. " is held by the run " .. issue.claim, 0)
			end
			local where = to and ("the chat " .. to) or "a new chat"
			local answer = heiko.await(heiko.cmd.allow({
				title = (to and "Send " or "Start a chat on ") .. issue.id .. (to and (" to " .. to) or ""),
				text = "**" .. heiko.text.escape_rich(issue.title) .. "**, in " .. where .. ", with it claimed there.",
			}))
			if not answer.allowed then
				if answer.reason ~= nil and answer.reason ~= "" then
					return "The person did not allow it: " .. answer.reason
				end
				return "The person did not allow it."
			end
			-- Re-read store after awaiting the person: another run or action
			-- may have claimed the issue meanwhile.
			issue = issues.find(issues.all(STORE), args.id)
			if issue.claim and issue.claim ~= env.run.id and issue.claim ~= to then
				return issue.id .. " is held by the run " .. issue.claim .. " now: nothing was started"
			end
			local at = heiko.now(env)
			if to then
				local ok, err = pcall(heiko.await, heiko.cmd.chats.steer({ run = to, text = opening(issue) }))
				if not ok then
					return issue.id .. " was not sent: " .. tostring(err)
				end
				run_tx(model, function(store)
					local cur = issues.find(issues.all(store), args.id)
					if cur.claim and cur.claim ~= to then
						issues.let_go(store, at, cur.id, cur.claim, "Sent to the chat " .. to .. ".", "the person")
					end
					issues.claim(store, at, cur.id, to)
					bump(store)
				end)
				return "Sent " .. issue.id .. " to the chat " .. to .. ", which holds it."
			end
			return start_chat(model, at, issue.id, { release_run = env.run.id })
		end,
		subject = "id",
	},
	todo_steps = {
		kind = "change",
		description = "Replace this run's steps with a new list: your own checklist of how you mean to do what you are doing. Each step has its text and a status, pending, in_progress or done; at most one is in progress. Send the whole list each time.",
		parameters = object({
			steps = {
				type = "array",
				items = object({
					text = { type = "string" },
					status = { type = "string", enum = { "pending", "in_progress", "done" } },
				}, { "text", "status" }),
			},
		}, { "steps" }),
		call = function(args, model, env)
			local list, why = steps.check(args.steps)
			if list == nil then
				error(why, 0)
			end
			-- A promoted step keeps the issue it became.
			for at, step in ipairs(list) do
				local was = (model.steps or {})[at]
				if was and was.issue and was.text == step.text then
					step.issue = was.issue
				end
			end
			model.steps = list
			model.step_calls = model.step_calls or array({})
			table.insert(model.step_calls, env.run.call)
			-- A list all done leaves its line where this call is; sent
			-- again, the line moves here.
			if steps.done(list) == #list and #list > 0 then
				model.finished = model.finished or array({})
				local last = model.finished[#model.finished]
				local same = last ~= nil and #last.steps == #list
				for at, step in ipairs(list) do
					same = same and last.steps[at].text == step.text
				end
				if same then
					table.remove(model.finished)
				end
				table.insert(model.finished, { call = env.run.call, steps = list })
			end
			return { steps = #list, done = steps.done(list) }
		end,
		-- How far the list is; its line shows only where a view leaves it
		-- one (ADR 0064).
		step = function(input)
			local counted = input.result
			return { receipt = { ui.receipt.measure(counted.done .. " of " .. counted.steps .. " done") } }
		end,
	},
}

-- What the person's move of a card stands for. Runs outside `atomic` because
-- moving to `in_progress` performs an external `cmd.chats.start` side effect.
local function move(args, model, env)
	local at = heiko.now(env)
	local id, to = args.card, args.to
	if to == "in_progress" then
		return start_chat(model, at, id, { expect_column = args.from })
	end
	return run_tx(model, function(store)
		local all = issues.all(store)
		local issue = issues.find(all, id)
		-- Moved on another device first: this move is refused, not lost.
		local now_in = views.column_of(all, id, at)
		if args.from and now_in ~= args.from then
			error(id .. " is in " .. (now_in or "no column") .. " now: it moved elsewhere first", 0)
		end
		if to == now_in then
			return nil
		end
		if to == "done" then
			store.put("ask", { kind = "close", issue = id })
		elseif to == "blocked" then
			store.put("ask", { kind = "block", issue = id })
		elseif to == "ready" then
			if issue.status == "closed" then
				issues.reopen(store, at, id)
			elseif issue.claim then
				issues.let_go(store, at, id, issue.claim, "The person moved it back to ready; the run goes on without it.", "the person")
			elseif issue.status == "blocked" or issue.status == "deferred" then
				issues.update(store, at, { id = id, status = "open" })
			elseif #graph.blockers(all, id) > 0 then
				error(id .. " waits on " .. table.concat(graph.blockers(all, id), ", "), 0)
			end
		end
		bump(store)
		return nil
	end)
end

local actions = {
	move = move,
	start = function(args, model, env)
		return start_chat(model, heiko.now(env), args.issue)
	end,
	ask = function(args, model, env)
		store_of().put("ask", { kind = args.kind, issue = args.issue })
		bump(STORE)
	end,
	cancel = function(args, model, env)
		store_of().delete("ask")
		bump(STORE)
	end,
	close = function(args, model, env)
		local store = store_of()
		local ask = store.get("ask")
		if not ask then
			return nil
		end
		issues.close(store, heiko.now(env), ask.issue, args.text ~= "" and args.text or "Closed from the board.")
		store.delete("ask")
		bump(store)
	end,
	block = function(args, model, env)
		local store = store_of()
		local ask = store.get("ask")
		if not ask then
			return nil
		end
		local on = string.match(args.text or "", "^%s*(td%-[%w%.]+)%s*$")
		local all = issues.all(store)
		if on and all[on] then
			issues.link(store, heiko.now(env), ask.issue, "blocks", on)
			local issue = issues.all(store)[ask.issue]
			if issue.claim then
				issues.let_go(store, heiko.now(env), issue.id, issue.claim, "Blocked on " .. on .. ".", "the person")
			end
		else
			issues.update(store, heiko.now(env), { id = ask.issue, status = "blocked", blocked = args.text })
		end
		store.delete("ask")
		bump(store)
	end,
	reopen = function(args, model, env)
		issues.reopen(store_of(), heiko.now(env), args.id)
		bump(STORE)
	end,
	defer = function(args, model, env)
		issues.defer(store_of(), heiko.now(env), args.id, args["until"])
		bump(STORE)
	end,
	let_go = function(args, model, env)
		local store = store_of()
		local issue = issues.find(issues.all(store), args.id)
		if issue.claim then
			issues.let_go(store, heiko.now(env), issue.id, issue.claim, "The person let it go; the run goes on without it.", "the person")
		end
		bump(store)
	end,
	check = function(args, model, env)
		issues.check(store_of(), heiko.now(env), args.id, args.at, args.done)
		bump(STORE)
	end,
	-- A comment on the issue the panel shows; commits the comment atomically
	-- first, then steers any active claiming run once outside CAS.
	comment = function(args, model, env)
		local id = args.issue or (args.params and args.params.issue)
		if not id then
			return nil
		end
		local issue = run_tx(model, function(store)
			local saved = issues.comment(store, heiko.now(env), id, args.text, "the person")
			bump(store)
			return saved
		end)
		if issue.claim and issue.claim ~= "starting" then
			heiko.await(heiko.cmd.chats.steer({ run = issue.claim, text = "On " .. issue.id .. ": " .. args.text }))
		end
	end,
	-- Undoes a change a run's card shows.
	undo = function(args, model, env)
		local store = store_of()
		-- The issue's note says so, and has nothing more to undo.
		local was = args.restore
		local note = note_of(model, args.forget or (was and was.id))
		if note then
			note.undo = nil
			table.insert(note.said, "undone")
			if was then
				note.title = was.title
				note.closed = was.status == "closed" or nil
			end
		end
		if args.forget then
			issues.delete(store, heiko.now(env), args.forget)
		elseif args.restore then
			local issue = args.restore
			-- A claim comes back only with its run going on: an ended run's
			-- would hold the issue with nothing to let it go, so the issue
			-- goes back to open, as an ended run's does.
			if issue.claim ~= nil and not (issue.claim == env.run.id and env.run.live) then
				issue = table.clone(issue)
				issue.claim = nil
				if issue.status == "in_progress" then
					issue.status = "open"
				end
			end
			store.put("issue/" .. issue.id, issue)
		end
		bump(store)
	end,
	-- A step of the run's becomes an issue, found while its issue.
	promote = function(args, model, env)
		local store = store_of()
		local step = (model.steps or {})[tonumber(args.at) or 0]
		if not step then
			return nil
		end
		local issue = issues.create(store, heiko.now(env), { title = step.text, found_while = held(store, env.run.id) })
		-- The steps as they are now: promoted only if it is still that step.
		local still = (model.steps or {})[tonumber(args.at) or 0]
		if still and still.text == step.text then
			promote(model, args.at, issue.id)
		end
		bump(store)
	end,
	-- Beads' JSONL the person pasted, into this repository.
	import = function(args, model, env)
		local store = store_of()
		local n = issues.import(store, heiko.now(env), beads.import(args.text or ""))
		bump(store)
		return "Imported " .. heiko.count.plural(n, "issue") .. "."
	end,
}

-- How many steps the band shows at once.
local BAND_STEPS = 5

-- The step the list is on: the one in progress, else the first not
-- done, else the last.
local function focus(list)
	for at, step in ipairs(list) do
		if step.status == "in_progress" then
			return at
		end
	end
	for at, step in ipairs(list) do
		if step.status ~= "done" then
			return at
		end
	end
	return #list
end

-- The band's lines for the run's steps: at most BAND_STEPS of them, from
-- one before the step it is on, with how many more there are done above
-- and to come below.
local function step_lines(list)
	local lines = {}
	local last = math.min(#list, math.max(1, focus(list) - 1) + BAND_STEPS - 1)
	local first = math.max(1, last - BAND_STEPS + 1)
	if first > 1 then
		table.insert(lines, ui.toned("+ " .. (first - 1) .. " done", "neutral", true))
	end
	for at = first, last do
		local step = list[at]
		local line = step.text
		if step.issue then
			line = line .. " → " .. step.issue
		end
		local current = step.status == "in_progress"
		local row = { check(step.status == "done", tostring(at), current), current and ui.text(line) or ui.toned(line, "neutral") }
		if step.status ~= "done" and not step.issue then
			table.insert(row, ui.spacer())
			table.insert(row, ui.button("make an issue", "promote", { at = at }))
		end
		table.insert(lines, ui.row(row))
	end
	if last < #list then
		table.insert(lines, ui.toned("+ " .. (#list - last) .. " more", "neutral", true))
	end
	return lines
end

-- What the band shows of the issue the run holds, kept in the model as
-- a hook leaves the store: the view draws from it, and waits on nothing.
local function refresh(model, env)
	local run = env.run and env.run.id
	if run == nil then
		return
	end
	local all = issues.all(STORE)
	local id = nil
	for other, issue in pairs(all) do
		if issue.claim == run and (id == nil or other < id) then
			id = other
		end
	end
	if not id then
		model.held = nil
		return
	end
	local issue = all[id]
	local found = array({})
	for other, candidate in pairs(all) do
		for _, link in ipairs(candidate.links or {}) do
			if link.kind == "found_while" and link.id == id then
				table.insert(found, other)
			end
		end
	end
	table.sort(found)
	local ready = graph.ready(all, heiko.now(env))
	local next = array({})
	for n = 1, math.min(3, #ready) do
		table.insert(next, ready[n])
	end
	local criteria = array({})
	for _, criterion in ipairs(issue.criteria or {}) do
		table.insert(criteria, { text = criterion.text, done = criterion.done == true })
	end
	model.held = { id = id, title = issue.title, criteria = criteria, found = found, next = next }
end

-- `f` as a hook that leaves the band's issue as the store has it.
local function refreshing(f, is_external)
	local whole = is_external and f or atomic(f)
	return function(input, model, env)
		local out = whole(input, model, env)
		-- What it wrote goes in as this reads: the step ends here.
		refresh(model, env)
		return out
	end
end

-- The step in progress, for the run's header: nil when none is.
local function doing(model)
	for _, step in ipairs(model.steps or {}) do
		if step.status == "in_progress" then
			return step.text
		end
	end
	return nil
end

-- The band over the composer, open until the person folds it: the run's
-- steps, from when it writes them until the next message after they are
-- all done, and the issue it holds with its criteria.
local function band(model)
	local list = model.steps or {}
	local held_issue = model.held
	local id = held_issue and held_issue.id
	local shown = #list > 0
	local finished = shown and steps.done(list) == #list
	local lead, lines = {}, {}
	if shown then
		local inks, on = {}, nil
		for at, step in ipairs(list) do
			if step.status == "in_progress" then
				on = at
			end
			table.insert(inks, step.status == "done" and "good" or step.status == "in_progress" and "warn" or "neutral")
		end
		table.insert(lead, ui.pips(inks))
		if finished then
			table.insert(lead, ui.toned(#list .. " of " .. #list, "good", true))
			table.insert(lead, ui.toned("all done", "good"))
		else
			table.insert(lead, ui.toned((on or steps.done(list)) .. " of " .. #list, "warn", true))
			table.insert(lead, on and ui.text(list[on].text) or ui.toned(held_issue and held_issue.title or "Steps", "neutral"))
		end
	end
	if held_issue then
		local done, total = 0, #held_issue.criteria
		for _, criterion in ipairs(held_issue.criteria) do
			if criterion.done then
				done += 1
			end
		end
		local name = { ui.toned(id, "good", true), ui.text(held_issue.title) }
		if total > 0 then
			table.insert(name, ui.toned(done .. "/" .. total, "neutral", true))
		end
		if shown then
			table.insert(lines, ui.row(name))
		else
			lead = name
		end
		for _, criterion in ipairs(held_issue.criteria) do
			table.insert(lines, ui.row({ check(criterion.done), ui.toned(criterion.text, criterion.done and "good" or "neutral") }))
		end
		if #held_issue.found > 0 then
			table.insert(lines, ui.mono("found: " .. table.concat(held_issue.found, ", ")))
		end
		if #held_issue.next > 0 then
			table.insert(lines, ui.mono("next ready: " .. table.concat(held_issue.next, ", ")))
		end
	end
	if shown then
		for _, line in ipairs(step_lines(list)) do
			table.insert(lines, line)
		end
	end
	if #lead == 0 then
		return nil, nil
	end
	if #lines == 0 then
		return ui.row(lead), id
	end
	return ui.section("todo-band", "", lines, { small = true, open = true, lead = lead }), id
end

local EXTERNAL_ACTIONS = { move = true, start = true, comment = true }

for _, tool in pairs(tools) do
	tool.call = refreshing(tool.call, tool.external == true)
	tool.external = nil
end
for name, action in pairs(actions) do
	actions[name] = refreshing(action, EXTERNAL_ACTIONS[name] == true)
end

-- How many ready issues Home lists.
local HOME_ROWS = 3

-- What Home lists of the repository: the first ready issues, each
-- putting what a run on it starts with in the new run's composer.
local function home(all, ready)
	local rows = array({})
	for n = 1, math.min(HOME_ROWS, #ready) do
		local issue = all[ready[n]]
		table.insert(rows, {
			id = issue.id,
			title = issue.title,
			detail = "P" .. issue.priority,
			write = "Work on " .. issue.id .. ": " .. issue.title .. ".",
		})
	end
	return { title = "Ready to pick up", meta = "this repository's issues", rows = rows }
end

return heiko.plugin({
	uses = { store = true, chats = true },
	tools = tools,
	actions = actions,
	pages = { board = views.board_page },
	repo_nav = { label = "Todo", page = "board", icon = "list" },
	repo_data = function(_, model, env)
		local ok, all = pcall(issues.all, STORE)
		if not ok then
			return {}
		end
		local ready = graph.ready(all, heiko.now(env))
		return {
			rev = STORE.get("rev") or 0,
			ready = #ready,
			nav = { badge = #ready > 0 and tostring(#ready) or nil, detail = #ready .. " ready" },
			home = home(all, ready),
		}
	end,
	start = function(plan, model, env)
		-- A list all done stays over the composer until the next message.
		local list = model.steps or {}
		if #list > 0 and steps.done(list) == #list then
			model.steps = nil
		end
		refresh(model, env)
		return heiko.start({ instructions = PROMPT })
	end,
	-- What another run or the board changed shows in the band by the
	-- next turn.
	turn_end = function(_, model, env)
		refresh(model, env)
	end,
	-- A claim is its run's: as the run ends, what it holds goes back to
	-- open, with what it did and the steps it left.
	run_end = atomic(function(run, model, env)
		local held = issues.held_by(STORE, env.run.id)
		-- The steps as they are now, after the read.
		local left = {}
		for _, step in ipairs(model.steps or {}) do
			if step.status ~= "done" then
				table.insert(left, "- " .. step.text)
			end
		end
		local said = run.text and (heiko.text.prefix(run.text, 600)) or ""
		local note = "The run " .. env.run.id .. " ended (" .. tostring(run.stop) .. ")."
		if said ~= "" then
			note = note .. " It said: " .. said
		end
		if #left > 0 then
			note = note .. "\n\nSteps it left:\n" .. table.concat(left, "\n")
		end
		for _, id in ipairs(held) do
			issues.let_go(STORE, heiko.now(env), id, env.run.id, note)
		end
		if #held > 0 then
			bump(STORE)
		end
		model.held = nil
	end),
	-- As heiko starts: what the runs it found cut off held goes back to
	-- open, and no chat is being started any more.
	recover = atomic(function(input, model, env)
		local any = false
		for _, run in ipairs(input.runs or {}) do
			for _, id in ipairs(issues.held_by(STORE, run)) do
				issues.let_go(STORE, heiko.now(env), id, run, "heiko closed while the run " .. run .. " was going.", "heiko")
				any = true
			end
		end
		for _, id in ipairs(issues.held_by(STORE, "starting")) do
			issues.let_go(STORE, heiko.now(env), id, "starting", nil)
			any = true
		end
		if any then
			bump(STORE)
		end
	end),
	view = function(model, env)
		local drawn, id = band(model)
		return { band = drawn, doing = doing(model), row = id and { line = id } or nil, calls = folded(model) }
	end,
})
