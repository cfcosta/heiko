-- Issues own runs (ADR 0075): the whole life of a project's issues,
-- held to a plain model. Runs start on issues, with none, and as forks;
-- runs with none research, then open their issue or join one; runs
-- propose moves and links, land and end; the person saves issues,
-- confirms and refuses. The model says, before each step, what the
-- plugin must do: which column each issue is kept in and shows in, the
-- runs it has, and the one move that may wait for it.
--
-- A column changes in four places only, and the model has no other:
-- a run starts on an issue that is ready, a run's agent opens its issue
-- or joins a ready one, the person confirms a move, and the person
-- moves an issue by hand to Ready, Blocked or Done (ADR 0079).
--
-- A run started on no issue has none, and is in no issue's runs, until
-- its agent opens one: one call makes it, the agent's, made in that
-- run, In progress, with that run its run. A run with no issue proposes
-- no move of its own: its end and its landing propose nothing.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local COLUMNS = { "ready", "in_progress", "in_review", "blocked", "done" }
local TITLE = { ready = "Ready", in_progress = "In progress", in_review = "In review", blocked = "Blocked", done = "Done" }
local AT = { ready = 1, in_progress = 2, in_review = 3, blocked = 4, done = 5 }

-- The world: one project's store, a clock, and the model.
local function world()
	return {
		store = {},
		clock = 0,
		chats = 0,
		-- The model: issues by id, the runs that started and the moves
		-- that wait.
		issues = {},
		ids = {},
		runs = {},
		run_ids = {},
		parents = {},
		moves = {},
		declined = {},
		seq = 0,
		-- What runs proposed, to ask again.
		asked = {},
	}
end

-- The clock's start, in seconds since 1970.
local BASE = require("time").parse("2026-11-05T09:00:00Z")

local function iso(n)
	return string.format("2026-11-05T%02d:%02d:%02dZ", 9 + n // 3600, (n // 60) % 60, n % 60)
end

-- A fake run `id` of the project, at the world's time.
local function run_of(w, id)
	return t.run({
		id = id or "person",
		store = w.store,
		now = iso(w.clock),
		chats = {
			start = function()
				w.chats += 1
				return { run = "chat-" .. w.chats }
			end,
		},
	})
end

-- The model's questions.
local function open_blockers(w, id)
	local out = {}
	for _, by in ipairs(w.issues[id].links) do
		if w.issues[by].column ~= "done" then
			table.insert(out, by)
		end
	end
	table.sort(out)
	return out
end

local function shown(w, id)
	if w.issues[id].column == "ready" and #open_blockers(w, id) > 0 then
		return "blocked"
	end
	return w.issues[id].column
end

local function linked(w, id, on)
	return table.find(w.issues[id].links, on) ~= nil
end

-- Whether `from` blocks `to`, through any number of issues.
local function reaches(w, from, to)
	local seen = {}
	local function walk(at)
		if at == to then
			return true
		end
		if seen[at] then
			return false
		end
		seen[at] = true
		for _, next in ipairs(w.ids) do
			if linked(w, next, at) and walk(next) then
				return true
			end
		end
		return false
	end
	return walk(from)
end

-- Whether `on` may come to block `id`.
local function may_block(w, on, id)
	return on ~= id and not reaches(w, id, on)
end

local function may_close(w, id)
	if w.issues[id].type ~= "epic" then
		return true
	end
	for _, other in ipairs(w.ids) do
		if w.issues[other].parent == id and w.issues[other].column ~= "done" then
			return false
		end
	end
	return true
end

-- The model's one way to change a column.
local function place(w, id, column)
	if w.issues[id].column ~= column then
		w.issues[id].column = column
		w.declined[id] = nil
	end
end

-- Drops the moves with nothing left to ask.
local function settle(w)
	for _, id in ipairs(w.ids) do
		local move = w.moves[id]
		if move then
			local keep = shown(w, id) ~= move.to
			if keep and move.on then
				if move.unlink then
					keep = linked(w, id, move.on)
				else
					keep = w.issues[move.on].column ~= "done"
				end
			end
			if not keep then
				w.moves[id] = nil
			end
		end
	end
end

-- What a proposal comes to in the model: "error", "none", or "made".
local function propose(w, ask)
	local id = ask.issue
	if shown(w, id) == ask.to then
		return "none"
	end
	if ask.to == "done" and not may_close(w, id) then
		return "error"
	end
	if ask.on then
		if ask.unlink then
			if not linked(w, id, ask.on) then
				return "error"
			end
		else
			if w.issues[ask.on].column == "done" then
				return "error"
			end
			if not linked(w, id, ask.on) and not may_block(w, ask.on, id) then
				return "error"
			end
		end
	end
	local what = ask.on or ask.blocked
	local declined = w.declined[id]
	if declined and not ask.again then
		if declined.run == ask.run and declined.to == ask.to and declined.what == what then
			return "none"
		end
	end
	if ask.again then
		w.declined[id] = nil
	end
	w.seq += 1
	w.moves[id] = { n = w.seq, to = ask.to, run = ask.run, on = ask.on, blocked = ask.blocked, unlink = ask.unlink }
	return "made"
end

local function add_issue(w, id, issue)
	t.equal(w.issues[id], nil, "a new issue's id is new: " .. tostring(id))
	issue.links = issue.links or {}
	issue.runs = issue.runs or {}
	issue.type = issue.type or "task"
	issue.priority = issue.priority or 2
	w.issues[id] = issue
	table.insert(w.ids, id)
	table.sort(w.ids)
end

-- A run that started on no issue, in the model.
local function bare(w, run, parent)
	table.insert(w.run_ids, run)
	w.parents[run] = parent
end

-- A run joins `id` in the model: as it starts, or later, `known` once
-- it has started.
local function join(w, run, id, parent, known)
	w.runs[run] = id
	if not known then
		table.insert(w.run_ids, run)
		w.parents[run] = parent
	end
	table.insert(w.issues[id].runs, run)
	if shown(w, id) == "ready" then
		place(w, id, "in_progress")
	end
	settle(w)
end

-- The ids in the store that the model does not know yet.
local function new_ids(w)
	local out = {}
	for key, kept in pairs(w.store) do
		if string.sub(key, 1, 6) == "issue/" and w.issues[kept.id] == nil then
			table.insert(out, kept.id)
		end
	end
	return out
end

local function book_of(w)
	return run_of(w, "reader"):project_data()
end

-- The store, as a value to compare.
local function kept(w)
	return json.decode(json.encode({ store = w.store }))
end

local function an_issue(w, draw)
	t.assume(#w.ids > 0)
	return draw(g.sampled_from(w.ids))
end

local function a_run(w, draw)
	t.assume(#w.run_ids > 0)
	return draw(g.sampled_from(w.run_ids))
end

-- A run that may have started, or not: tools run in either.
local function any_run(w, draw)
	if #w.run_ids > 0 and draw(g.booleans({ p = 0.8 })) then
		return draw(g.sampled_from(w.run_ids))
	end
	return "stray"
end

local function tick(w, draw)
	-- Often the same second, so ages tie.
	if draw(g.booleans()) then
		w.clock += draw(g.integers({ min = 1, max = 90 }))
	end
end

-- Calls `f`, which must fail exactly when `fails`, and then have
-- changed nothing.
local function attempt(w, fails, f, what)
	local before = fails and kept(w) or nil
	local ok, out = pcall(f)
	t.equal(ok, not fails, what .. (ok and " went through" or (": " .. tostring(out))))
	if fails then
		t.equal(kept(w), before, what .. " failed, and changed nothing")
	end
	return out
end

local words = g.sampled_from({ "Fix the retry loop", "Draw the board", "Jitter", "Write it down", "Audit the lanes" })

local rules = {}

-- The person's "Save for later".
rules.save = {
	weight = 2,
	run = function(w, draw)
		tick(w, draw)
		local text = draw(words) .. " " .. #w.ids
		run_of(w):action("save", { text = text })
		local made = new_ids(w)
		t.equal(#made, 1, "one issue saved")
		add_issue(w, made[1], { column = "ready", created = w.clock, maker = "person", title = text, description = "" })
	end,
}

-- The agent files one, born waiting or not, in an epic or not.
rules.create = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		local run = any_run(w, draw)
		local args = { title = draw(words) .. " " .. #w.ids, priority = "P" .. draw(g.integers({ min = 0, max = 4 })) }
		args.type = draw(g.sampled_from({ "task", "task", "bug", "epic" }))
		local epics = {}
		for _, id in ipairs(w.ids) do
			if w.issues[id].type == "epic" then
				table.insert(epics, id)
			end
		end
		local parent
		if #epics > 0 and draw(g.booleans({ p = 0.3 })) then
			parent = draw(g.sampled_from(epics))
			args.parent = parent
		end
		local blockers = {}
		if #w.ids > 0 and draw(g.booleans({ p = 0.4 })) then
			for _, by in ipairs(draw(g.lists(g.sampled_from(w.ids), { min = 1, max = 2, unique = true }))) do
				table.insert(blockers, by)
			end
			args.blocked_by = blockers
		end
		local filed = run_of(w, run):tool("issue_create", args).issue
		add_issue(w, filed.id, {
			column = "ready",
			created = w.clock,
			maker = "agent",
			title = args.title,
			description = "",
			made_in = run,
			links = blockers,
			type = args.type,
			parent = parent,
			priority = tonumber(string.sub(args.priority, 2)),
		})
		t.equal(filed.column, shown(w, filed.id), "the column a new issue shows in")
	end,
}

-- A run starts on an issue: by the person's press on its card, which
-- asks heiko for the run, or told by heiko alone.
rules.start_on = {
	weight = 4,
	run = function(w, draw)
		tick(w, draw)
		local id = an_issue(w, draw)
		local run
		if shown(w, id) ~= "done" and draw(g.booleans()) then
			local r = run_of(w)
			local before = kept(w)
			r:action("start", { issue = id })
			t.equal(#r.chats, 1, "the press asks for one run")
			t.equal(r.chats[1].issue, id)
			-- Asking for the run moves nothing: heiko tells of it next.
			before.store.rev = w.store.rev
			t.equal(kept(w), before, "asking for a run changes no issue")
			run = "chat-" .. w.chats
		else
			w.chats += 1
			run = "run-" .. w.chats
		end
		t.equal(run_of(w):started({ run = run, issue = id, text = "Work on it." }), id)
		join(w, run, id)
	end,
}

-- A run starts with no issue, or one that is not there: it has none,
-- and nothing is written.
rules.start_new = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		w.chats += 1
		local run = "run-" .. w.chats
		local named = draw(g.sampled_from({ "none", "is-nope" }))
		local before = kept(w)
		local id = run_of(w):started({
			run = run,
			issue = named ~= "none" and named or nil,
			text = draw(words) .. " " .. #w.ids .. "\nAnd more.",
		})
		t.equal(id, nil, "a run started on no issue has none")
		t.equal(kept(w), before, "and nothing is made")
		bare(w, run)
	end,
}

-- A fork works on its parent's issue; a fork of a run with none has
-- the one heiko names, if there is one, else none.
rules.fork = {
	weight = 2,
	run = function(w, draw)
		tick(w, draw)
		local parent = a_run(w, draw)
		w.chats += 1
		local run = "fork-" .. w.chats
		local of_parent = w.runs[parent]
		-- heiko names the parent's issue; a fork that names none, or
		-- another, is its parent's all the same.
		local named = draw(g.sampled_from({ "its", "its", "none", "other" }))
		local issue = of_parent
		if named == "none" then
			issue = nil
		elseif named == "other" and #w.ids > 0 then
			issue = draw(g.sampled_from(w.ids))
		end
		local id = of_parent or issue
		t.equal(run_of(w):started({ run = run, parent = parent, issue = issue, text = "Try it another way." }), id)
		if id then
			join(w, run, id, parent)
		else
			bare(w, run, parent)
		end
	end,
}

-- A run with no issue: one heiko told of, or one it never did.
local function a_bare_run(w, draw)
	local out = {}
	for _, run in ipairs(w.run_ids) do
		if w.runs[run] == nil then
			table.insert(out, run)
		end
	end
	if #out > 0 and draw(g.booleans({ p = 0.9 })) then
		return draw(g.sampled_from(out))
	end
	-- One heiko never told of: the first such that has opened none.
	local n = draw(g.integers({ min = 1, max = 3 }))
	while w.runs["stray-" .. n] ~= nil do
		n += 1
	end
	return "stray-" .. n
end

-- A run with no issue researches: it reads, searches and lists, and
-- heiko asks again at each step's end. Nothing is written; it still has
-- none.
rules.research = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		local run = a_bare_run(w, draw)
		local r = run_of(w, run)
		local before = kept(w)
		for _ = 1, draw(g.integers({ min = 1, max = 3 })) do
			local look = draw(g.sampled_from({ "show", "list", "search", "ready" }))
			if look == "show" then
				t.equal(r:tool("issue_show", {}).issue, nil, run .. " has no issue to show")
			elseif look == "list" then
				r:tool("issue_list", {})
			elseif look == "search" then
				r:tool("issue_search", { text = "the" })
			else
				r:tool("issue_ready", {})
			end
			t.equal(run_of(w):started({ run = run, text = "" }), nil, "asked again, " .. run .. " has none")
		end
		t.equal(kept(w), before, "research writes nothing")
		t.equal(r:view().band, nil, "no issue, no band")
	end,
}

-- A run's agent opens its issue as its work turns to changing code: a
-- new one, or one there is by its id. A run that has one opens none,
-- and no run joins one that is Done.
rules.open = {
	weight = 4,
	run = function(w, draw)
		tick(w, draw)
		local run = draw(g.booleans({ p = 0.85 })) and a_bare_run(w, draw) or any_run(w, draw)
		local had = w.runs[run]
		local joins = #w.ids > 0 and draw(g.booleans({ p = 0.4 }))
		local args
		if joins then
			args = { id = an_issue(w, draw) }
		else
			args = { title = draw(words) .. " by " .. run, description = "Found the root cause in " .. run .. "." }
		end
		local fails = had ~= nil or (joins and w.issues[args.id].column == "done")
		local out = attempt(w, fails, function()
			return run_of(w, run):tool("issue_open", args)
		end, run .. " opening its issue")
		if fails then
			return
		end
		local known = table.find(w.run_ids, run) ~= nil
		if joins then
			t.equal(out.issue.id, args.id, "the issue it joined")
			join(w, run, args.id, nil, known)
		else
			local id = out.issue.id
			t.equal(new_ids(w), { id }, "exactly one issue is made")
			add_issue(w, id, { column = "in_progress", created = w.clock, maker = "agent", made_in = run, title = args.title, description = args.description })
			join(w, run, id, nil, known)
		end
		-- heiko asks again: the run's issue now.
		t.equal(run_of(w):started({ run = run, text = "" }), w.runs[run])
	end,
}

-- heiko tells of a run twice: the second changes nothing. A run with
-- no issue it asks again naming none, as it does as each step ends.
rules.start_again = function(w, draw)
	local run = a_run(w, draw)
	local before = kept(w)
	local named = w.runs[run] and #w.ids > 0 and draw(g.booleans()) and draw(g.sampled_from(w.ids)) or nil
	t.equal(run_of(w):started({ run = run, issue = named, text = "Again." }), w.runs[run])
	t.equal(kept(w), before, "a run told of twice")
end

-- The run `run` proposes `to` for the issue `id` (its own when nil),
-- with `reason`: an issue's id for one to wait on, when `on`. Held to
-- what the model says comes of it.
local function proposes(w, run, id, to, reason, on)
	local of = id or w.runs[run]
	local ask = { issue = of, to = to, run = run }
	if to == "blocked" and on then
		ask.on = reason
	elseif to == "blocked" then
		ask.blocked = reason
	end
	local before = w.moves[of]
	local came = propose(w, ask)
	local out = attempt(w, came == "error", function()
		return run_of(w, run):tool("issue_propose", { id = id, to = to, reason = reason })
	end, "proposing " .. of .. " to " .. to)
	if came == "made" then
		t.equal(type(out.move), "string", "a move was made")
	elseif came == "none" then
		t.equal(out.move, nil, "no move was made: " .. tostring(out.line))
		t.equal(w.moves[of], before)
	end
	return came
end

-- A run proposes a move.
rules.propose = {
	weight = 6,
	run = function(w, draw)
		tick(w, draw)
		local run = any_run(w, draw)
		local id
		if w.runs[run] and draw(g.booleans()) then
			id = nil -- its own issue
		else
			id = an_issue(w, draw)
		end
		local to = draw(g.sampled_from({ "in_review", "done", "blocked" }))
		local reason = draw(g.sampled_from({ "it is finished", "ready", "the vendor's answer" }))
		local on = to == "blocked" and draw(g.booleans({ p = 0.7 }))
		if on then
			reason = an_issue(w, draw)
		end
		proposes(w, run, id, to, reason, on)
		table.insert(w.asked, { run = run, id = id or w.runs[run], to = to, reason = reason, on = on })
	end,
}

-- A run asks again what it asked before: the same move, of the same
-- issue. Refused meanwhile, and nothing changed, it is not asked; once
-- the issue's column changed, it is.
rules.propose_again = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		t.assume(#w.asked > 0)
		local ask = draw(g.sampled_from(w.asked))
		proposes(w, ask.run, ask.id, ask.to, ask.reason, ask.on)
	end,
}

-- A run links two issues: a blocking link that would move one is
-- proposed, any other is made.
rules.link = {
	weight = 5,
	run = function(w, draw)
		tick(w, draw)
		local run = any_run(w, draw)
		local a, b = an_issue(w, draw), an_issue(w, draw)
		local kind = draw(g.sampled_from({ "blocks", "blocked_by", "blocked_by", "related" }))
		local remove = draw(g.booleans({ p = 0.3 }))
		if kind == "related" then
			-- Nothing of the model: no column, no move.
			t.assume(not remove)
			attempt(w, a == b, function()
				run_of(w, run):tool("issue_link", { id = a, kind = kind, on = b })
			end, "relating " .. a .. " and " .. b)
			return
		end
		-- `on` blocks `id`.
		local id, on = a, b
		if kind == "blocks" then
			id, on = b, a
		end
		local came
		if remove then
			if not linked(w, id, on) then
				came = "error"
			else
				local open = open_blockers(w, id)
				if w.issues[id].column == "ready" and #open == 1 and open[1] == on then
					came = propose(w, { issue = id, to = "ready", run = run, on = on, unlink = true })
				else
					table.remove(w.issues[id].links, table.find(w.issues[id].links, on))
					settle(w)
					came = "linked"
				end
			end
		elseif linked(w, id, on) then
			came = "same"
		elseif not may_block(w, on, id) then
			came = "error"
		elseif shown(w, id) == "ready" and w.issues[on].column ~= "done" then
			came = propose(w, { issue = id, to = "blocked", run = run, on = on })
		else
			table.insert(w.issues[id].links, on)
			settle(w)
			came = "linked"
		end
		local out = attempt(w, came == "error", function()
			return run_of(w, run):tool("issue_link", { id = a, kind = kind, on = b, remove = remove })
		end, "linking " .. on .. " blocks " .. id)
		if came == "made" then
			t.equal(type(out.move), "string", "the link is proposed")
		elseif came ~= "error" then
			t.equal(out.move, nil, "no move for this link: " .. tostring(out.line))
		end
	end,
}

-- The actual move's id for the issue `id`.
local function move_id(w, id)
	for _, move in ipairs(book_of(w).issues.moves) do
		if move.issue == id then
			return move.id
		end
	end
	error("no move waits for " .. id, 0)
end

local function a_move(w, draw)
	local waiting = {}
	for _, id in ipairs(w.ids) do
		if w.moves[id] then
			table.insert(waiting, id)
		end
	end
	t.assume(#waiting > 0)
	return draw(g.sampled_from(waiting))
end

-- The person confirms the move that waits for `id`. Held to what the
-- model says comes of it.
local function confirms(w, id)
	local move = w.moves[id]
	local actual = move_id(w, id)
	local fails = false
	if move.to == "done" then
		fails = not may_close(w, id)
		if not fails then
			place(w, id, "done")
		end
	elseif move.on and move.unlink then
		table.remove(w.issues[id].links, table.find(w.issues[id].links, move.on))
	elseif move.on then
		if not linked(w, id, move.on) then
			fails = not may_block(w, move.on, id)
			if not fails then
				table.insert(w.issues[id].links, move.on)
			end
		end
		if not fails then
			-- To wait on an issue is to be Ready, and linked.
			place(w, id, "ready")
		end
	else
		place(w, id, move.to)
	end
	if not fails then
		w.moves[id] = nil
		settle(w)
	end
	attempt(w, fails, function()
		run_of(w):action("confirm", { move = actual })
	end, "confirming " .. id .. " to " .. move.to)
	-- Pressed again, as on another device: the move is gone.
	if not fails then
		local before = kept(w)
		run_of(w):action("confirm", { move = actual })
		t.equal(kept(w), before, "a move confirmed twice")
	end
end

-- The person confirms a move.
rules.confirm = {
	weight = 6,
	run = function(w, draw)
		tick(w, draw)
		confirms(w, a_move(w, draw))
	end,
}

-- The issue a move waits on goes to Done first: a run proposes it, the
-- person confirms, and the move that waited on it has nothing left to
-- ask.
rules.blocker_done = {
	weight = 2,
	run = function(w, draw)
		tick(w, draw)
		local blockers = {}
		for _, id in ipairs(w.ids) do
			local move = w.moves[id]
			if move and move.on and w.issues[move.on].column ~= "done" then
				table.insert(blockers, move.on)
			end
		end
		t.assume(#blockers > 0)
		local blocker = draw(g.sampled_from(blockers))
		if proposes(w, any_run(w, draw), blocker, "done", "it is finished") == "made" then
			confirms(w, blocker)
		end
	end,
}

-- The person refuses a move: every issue stays as it was.
rules.refuse = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		local id = a_move(w, draw)
		local move = w.moves[id]
		local actual = move_id(w, id)
		local before = book_of(w).issues.issues
		run_of(w):action("refuse", { move = actual })
		t.equal(book_of(w).issues.issues, before, "a refused move leaves every issue as it was")
		w.moves[id] = nil
		w.declined[id] = { run = move.run, to = move.to, what = move.on or move.blocked }
		local again = kept(w)
		run_of(w):action("refuse", { move = actual })
		t.equal(kept(w), again, "a move refused twice")
	end,
}

-- A run lands: its issue is proposed for Done.
rules.land = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		local run = draw(g.booleans({ p = 0.9 })) and a_run(w, draw) or "stray"
		local repos = draw(g.lists(g.sampled_from({ "heiko-agent", "heiko-plugins", "docs" }), { max = 3, unique = true }))
		local id = w.runs[run]
		local came = "none"
		if id and w.issues[id].column ~= "done" and may_close(w, id) then
			came = propose(w, { issue = id, to = "done", run = run, again = true })
			t.equal(came, "made")
		end
		local before = came == "none" and kept(w) or nil
		run_of(w):landed({ run = run, repos = repos })
		if before then
			t.equal(kept(w), before, "a landing with nothing to propose")
		end
	end,
}

-- A run ends: one that ended by itself, its issue In progress, proposes
-- In review. Nothing moves, and the run stays its issue's.
rules.run_end = {
	weight = 3,
	run = function(w, draw)
		tick(w, draw)
		local run = any_run(w, draw)
		local stop = draw(g.sampled_from({ "Stop", "Stop", "Cancelled", "Error" }))
		local id = w.runs[run]
		local came = "none"
		if stop == "Stop" and id and w.issues[id].column == "in_progress" then
			came = propose(w, { issue = id, to = "in_review", run = run })
		end
		local before = came == "none" and kept(w) or nil
		run_of(w, run):run_end({ stop = stop, text = "All done.\nThe tests pass." })
		if before then
			t.equal(kept(w), before, "a run's end with nothing to propose")
		end
	end,
}

-- Fields change; no column does.
rules.fields = {
	weight = 2,
	run = function(w, draw)
		tick(w, draw)
		local id = an_issue(w, draw)
		local by = any_run(w, draw)
		local r = run_of(w, by)
		local what = draw(g.sampled_from({ "update", "criteria", "check", "comment" }))
		if what == "update" then
			local priority = draw(g.integers({ min = 0, max = 4 }))
			r:tool("issue_update", { id = id, priority = "P" .. priority, title = "Renamed " .. id })
			w.issues[id].priority = priority
			w.issues[id].title = "Renamed " .. id
		elseif what == "criteria" then
			r:tool("issue_update", { id = id, criteria = { "it works", "it is fast" } })
			w.issues[id].criteria = 2
		elseif what == "check" then
			t.assume(w.issues[id].criteria ~= nil)
			r:tool("issue_check", { id = id, criterion = draw(g.integers({ min = 1, max = 2 })) })
		else
			r:tool("issue_comment", { id = id, text = "seen" })
		end
	end,
}

-- The columns the person may move `id` to by hand, in the page's order.
local function triage_moves(w, id)
	local column = w.issues[id].column
	local out = {}
	if column ~= "ready" then
		table.insert(out, "ready")
	end
	if column ~= "blocked" and column ~= "done" then
		table.insert(out, "blocked")
	end
	if column ~= "done" and may_close(w, id) then
		table.insert(out, "done")
	end
	return out
end

-- The person edits an issue's fields with no run: no column moves, and
-- the move that waits for it still waits.
rules.edit = {
	weight = 2,
	run = function(w, draw)
		tick(w, draw)
		local id = an_issue(w, draw)
		local args = { issue = id }
		if draw(g.booleans()) then
			args.title = draw(words) .. " (edited " .. id .. ")"
		end
		if draw(g.booleans()) then
			args.description = draw(g.sampled_from({ "", "Steps to reproduce.", "Seen on the phone." }))
		end
		if draw(g.booleans()) then
			args.priority = "P" .. draw(g.integers({ min = 0, max = 4 }))
		end
		local blank = draw(g.booleans({ p = 0.1 }))
		if blank then
			args.title = "   "
		end
		attempt(w, blank, function()
			run_of(w):action("edit", args)
		end, "editing " .. id)
		if blank then
			return
		end
		if args.title then
			w.issues[id].title = args.title
		end
		if args.description then
			w.issues[id].description = args.description
		end
		if args.priority then
			w.issues[id].priority = tonumber(string.sub(args.priority, 2))
		end
	end,
}

-- The person moves an issue by hand: a move its page offers goes
-- through and answers the move that waited for it; any other is
-- refused and changes nothing.
rules.triage = {
	weight = 4,
	run = function(w, draw)
		tick(w, draw)
		local id = an_issue(w, draw)
		local to = draw(g.sampled_from(COLUMNS))
		local offered = table.find(triage_moves(w, id), to) ~= nil
		local reason = draw(g.sampled_from({ "", "a duplicate", "waits on the vendor" }))
		attempt(w, not offered, function()
			run_of(w):action("triage", { issue = id, to = to, reason = reason })
		end, "moving " .. id .. " to " .. to .. " by hand")
		if not offered then
			return
		end
		place(w, id, to)
		w.moves[id] = nil
		settle(w)
		if to == "done" then
			local kept_issue = w.store["issue/" .. id]
			t.equal(kept_issue.close_reason, reason ~= "" and reason or "Closed by the person", "why " .. id .. " is done")
		elseif to == "blocked" then
			t.equal(w.store["issue/" .. id].blocked, reason ~= "" and reason or "something outside heiko", "what " .. id .. " waits for")
		end
	end,
}

-- The plugin against the model, after every step.
local function invariant(w)
	local data = book_of(w)
	local book = data.issues
	-- Every issue once, in its column, with its runs.
	local seen, at_column, ready = {}, 0, 0
	local last
	for _, issue in ipairs(book.issues) do
		local id = issue.id
		t.equal(seen[id], nil, id .. " is listed once")
		seen[id] = issue
		local model = w.issues[id]
		t.equal(model ~= nil, true, id .. " is an issue the model has")
		t.equal(issue.column, shown(w, id), "the column " .. id .. " shows in")
		t.equal(w.store["issue/" .. id].column, model.column, "the column " .. id .. " is kept in")
		t.equal(issue.runs, model.runs, "the runs of " .. id)
		t.equal(issue.priority, "P" .. model.priority, "the priority of " .. id)
		t.equal(issue.created, BASE + model.created, "when " .. id .. " was made")
		t.equal(issue.maker, model.maker, "who made " .. id)
		t.equal(issue.made_in, model.made_in, "the run " .. id .. " was made in")
		t.equal(issue.title, model.title, "the title of " .. id)
		t.equal(issue.description, model.description, "the description of " .. id)
		local offered = {}
		for _, button in ipairs(issue.triage) do
			t.equal(button.action, "triage", "a hand move is the triage action")
			t.equal(button.args.issue, id, "a hand move names its issue")
			table.insert(offered, button.args.to)
		end
		t.equal(offered, triage_moves(w, id), "the hand moves " .. id .. " offers")
		t.equal(table.find(issue.tags, "done") ~= nil, true, "every issue passes All done")
		t.equal(issue.shown_by, nil, id .. " was closed today, if at all")
		-- Columns in the board's order; in each, by priority, age, id.
		t.equal(AT[issue.column] >= at_column, true, "the columns come in order")
		if AT[issue.column] > at_column then
			at_column = AT[issue.column]
			last = nil
		end
		if last then
			local sorted = last.priority < issue.priority
				or (last.priority == issue.priority and last.created < issue.created)
				or (last.priority == issue.priority and last.created == issue.created and last.id < issue.id)
			t.equal(sorted, true, last.id .. " comes before " .. id)
		end
		last = issue
		if issue.column == "ready" then
			ready += 1
		end
	end
	t.equal(#book.issues, #w.ids, "every issue is listed")
	-- What waits on what, both ways, and only on what is listed.
	for _, issue in ipairs(book.issues) do
		local waits = {}
		for _, on in ipairs(issue.waits_on) do
			t.equal(seen[on.id] ~= nil, true, issue.id .. " waits on a listed issue")
			t.equal(on.title, seen[on.id].title)
			table.insert(waits, on.id)
			local back = false
			for _, blocked in ipairs(seen[on.id].blocks) do
				back = back or blocked.id == issue.id
			end
			t.equal(back, true, on.id .. " blocks " .. issue.id)
		end
		t.equal(waits, open_blockers(w, issue.id), "what " .. issue.id .. " waits on")
		for _, blocked in ipairs(issue.blocks) do
			t.equal(seen[blocked.id] ~= nil, true, issue.id .. " blocks a listed issue")
			t.equal(table.find(open_blockers(w, blocked.id), issue.id) ~= nil, true, blocked.id .. " waits on " .. issue.id)
		end
	end
	-- The count of ready issues, said three ways.
	t.equal(data.ready, ready, "project_data().ready")
	t.equal(data.nav, { detail = tostring(ready) }, "the count beside Issues, and no mark")
	-- Every run that has an issue is one issue's.
	local of_run = {}
	for _, issue in ipairs(book.issues) do
		for _, run in ipairs(issue.runs) do
			t.equal(of_run[run], nil, run .. " is one issue's")
			of_run[run] = issue.id
		end
	end
	-- A run with no issue is in no issue's runs, and so never on the
	-- board.
	for _, run in ipairs(w.run_ids) do
		t.equal(of_run[run], w.runs[run], "the issue of " .. run)
	end
	-- The moves that wait: one an issue at most, the model's, oldest
	-- first, none to the column its issue shows in.
	local waiting, order = {}, 0
	for _, move in ipairs(book.moves) do
		t.equal(waiting[move.issue], nil, "one move waits for " .. move.issue)
		waiting[move.issue] = move
		local model = w.moves[move.issue]
		t.equal(model ~= nil, true, "the model has a move for " .. move.issue)
		t.equal(seen[move.issue] ~= nil, true, "a move is of a listed issue")
		t.equal(move.to, model.to, "where " .. move.issue .. " would go")
		t.equal(move.run, model.run, "the run that proposed it")
		t.equal(move.to ~= seen[move.issue].column, true, "no move to the column " .. move.issue .. " is in")
		t.equal(model.n > order, true, "the moves come oldest first")
		order = model.n
		t.equal(move.confirm, { label = "Move to " .. TITLE[move.to], action = "confirm", args = { move = move.id } })
		t.equal(move.refuse, {
			label = "Leave in " .. TITLE[seen[move.issue].column],
			action = "refuse",
			args = { move = move.id },
		})
		t.equal(type(move.title) == "string" and move.title ~= "", true, "a move has its title")
		t.equal(type(move.line) == "string" and move.line ~= "", true, "a move has its line")
	end
	for _, id in ipairs(w.ids) do
		t.equal(waiting[id] ~= nil, w.moves[id] ~= nil, "whether a move waits for " .. id)
	end
	t.equal(#book.columns, #COLUMNS)
	-- As heiko starts again, nothing moves.
	local before = kept(w)
	run_of(w):recover({ runs = w.run_ids })
	t.equal(kept(w), before, "recover changes nothing")
end

t.machine("issues lifecycle", {
	init = world,
	steps = 40,
	rules = rules,
	invariant = invariant,
}, { cases = 100 })

-- The same ways in, taken while others wait (ADR 0056): the person is
-- asked, heiko starts a run, and meanwhile tools, presses and heiko's
-- own news go on. No model says what each must do; what holds of every
-- store does.
local function waiting(kind, answer)
	return function(...)
		if not coroutine.isyieldable() then
			return answer(...)
		end
		local given = coroutine.yield({ kind = kind, args = table.pack(...), answer = answer })
		if not given.ok then
			error(given.why, 0)
		end
		return table.unpack(given.values, 1, given.values.n)
	end
end

local started = 0

local function pick(world, draw)
	t.assume(world.ids ~= nil and #world.ids > 0)
	return world.ids[draw(g.integers({ min = 1, max = #world.ids }))]
end

local function a_started(world, draw)
	t.assume(world.runs ~= nil and #world.runs > 0)
	return world.runs[draw(g.integers({ min = 1, max = #world.runs }))]
end

-- heiko tells of the run `run` on `issue`.
local function tell(r, world, run, issue, parent)
	local id = r:started({ run = run, issue = issue, parent = parent, text = "Work." })
	world.runs = world.runs or {}
	world.of = world.of or {}
	if world.of[run] == nil then
		table.insert(world.runs, run)
		world.of[run] = id or false
	end
	t.equal(id or false, world.of[run], "a run's issue stays its issue")
	world.ids = world.ids or {}
	if id and not table.find(world.ids, id) then
		table.insert(world.ids, id)
	end
end

t.hooks("tools, presses, starts and landings in any order keep the store whole", {
	run = {
		id = "r1",
		now = "2026-11-05T09:00:00Z",
		allow = waiting("allow", function(_, draw)
			return { allowed = draw(g.booleans({ p = 0.8 })) }
		end),
		chats = {
			start = waiting("chats.start", function(chat)
				started += 1
				return { run = "chat-" .. started, issue = chat.issue }
			end),
		},
	},
	may_fail = function(hook, why)
		-- What a tool or a press may refuse: a move that cannot be, an
		-- issue that is not ready, a start heiko failed.
		-- Opening, from a run that has its issue already.
		return hook == "propose" or hook == "link" or hook == "dispatch" or hook == "confirm" or hook == "open"
	end,
	hooks = {
		create = {
			weight = 3,
			run = function(r, draw, world)
				world.ids = world.ids or {}
				t.assume(#world.ids < 6)
				local blocked_by = #world.ids > 0 and draw(g.booleans({ p = 0.3 })) and { world.ids[1] } or nil
				local filed = r:tool("issue_create", { title = "task " .. (#world.ids + 1), blocked_by = blocked_by })
				table.insert(world.ids, filed.issue.id)
			end,
		},
		save = function(r, draw, world)
			world.saved = (world.saved or 0) + 1
			t.assume(world.saved < 4)
			r:action("save", { text = "saved " .. world.saved })
		end,
		-- The person's press on a card: heiko starts the run, and tells
		-- of it once it has.
		start = {
			weight = 3,
			run = function(r, draw, world)
				local id = pick(world, draw)
				local said = r:action("start", { issue = id })
				local run = string.match(tostring(said), "Started the run (%S+) on")
				if run then
					tell(r, world, run, id)
				end
			end,
		},
		dispatch = {
			weight = 3,
			run = function(r, draw, world)
				local id = pick(world, draw)
				local said = r:tool("issue_dispatch", { id = id })
				local run = string.match(tostring(said), "Started the run (%S+) on")
				if run then
					tell(r, world, run, id)
				end
			end,
		},
		started = {
			weight = 2,
			run = function(r, draw, world)
				started += 1
				local issue = world.ids and #world.ids > 0 and draw(g.booleans()) and pick(world, draw) or nil
				tell(r, world, "run-" .. started, issue)
			end,
		},
		fork = function(r, draw, world)
			local parent = a_started(world, draw)
			started += 1
			tell(r, world, "fork-" .. started, world.of[parent] or nil, parent)
			t.equal(world.of["fork-" .. started], world.of[parent], "a fork's issue is its parent's")
		end,
		propose = {
			weight = 3,
			run = function(r, draw, world)
				local id = pick(world, draw)
				local to = draw(g.sampled_from({ "in_review", "done", "blocked" }))
				local reason = to == "blocked" and draw(g.booleans()) and pick(world, draw) or "because"
				r:tool("issue_propose", { id = id, to = to, reason = reason })
			end,
		},
		link = function(r, draw, world)
			r:tool("issue_link", { id = pick(world, draw), kind = "blocked_by", on = pick(world, draw), remove = draw(g.booleans({ p = 0.2 })) })
		end,
		confirm = {
			weight = 3,
			run = function(r, draw)
				local moves = r:project_data().issues.moves
				t.assume(#moves > 0)
				r:action("confirm", { move = moves[draw(g.integers({ min = 1, max = #moves }))].id })
			end,
		},
		refuse = function(r, draw)
			local moves = r:project_data().issues.moves
			t.assume(#moves > 0)
			r:action("refuse", { move = moves[draw(g.integers({ min = 1, max = #moves }))].id })
		end,
		landed = function(r, draw, world)
			r:landed({ run = a_started(world, draw), repos = { "heiko-agent" } })
		end,
		run_end = function(r, draw, world)
			r:run_end({ stop = draw(g.sampled_from({ "Stop", "Cancelled" })), text = "done" })
		end,
		comment = function(r, draw, world)
			r:tool("issue_comment", { id = pick(world, draw), text = "note" })
		end,
		-- The hooks' run opens its issue, once; or joins one there is.
		open = function(r, draw, world)
			local joins = world.ids and #world.ids > 0 and draw(g.booleans())
			local said = r:tool("issue_open", joins and { id = pick(world, draw) } or { title = "opened" })
			world.ids = world.ids or {}
			if not table.find(world.ids, said.issue.id) then
				table.insert(world.ids, said.issue.id)
			end
		end,
		recover = function(r, draw, world)
			-- Only with nothing under way: heiko starts with no hook going.
			t.assume(#world.under_way == 0)
			r:recover({ runs = world.runs or {} })
		end,
	},
	invariant = function(world)
		local store = world.run.store
		local rev = store.rev or 0
		t.equal(rev >= (world.last_rev or 0), true, "the store's rev never goes back")
		world.last_rev = rev
		-- No issue vanishes, and each is in a column there is.
		for _, id in ipairs(world.ids or {}) do
			local issue = store["issue/" .. id]
			t.equal(issue ~= nil, true, "an issue does not vanish: " .. id)
			t.equal(AT[issue.column] ~= nil, true, "a column there is: " .. tostring(issue.column))
			t.equal(issue.column == "done", issue.closed ~= nil, id .. " is closed exactly when Done")
		end
		-- Every run heiko told of is in its one issue, once.
		local of_run = {}
		for key, issue in pairs(store) do
			if string.sub(key, 1, 6) == "issue/" then
				for _, run in ipairs(issue.runs) do
					t.equal(of_run[run], nil, run .. " is one issue's")
					of_run[run] = issue.id
					t.equal(string.sub(run, 1, 8) ~= "starting", true, "a start under way is no run")
				end
			end
		end
		for _, run in ipairs(world.runs or {}) do
			t.equal(of_run[run] or false, world.of[run], "the issue of " .. run)
		end
		-- The book reads whole: ids once, moves of listed issues, one an
		-- issue, none to the column its issue shows in, and the ready
		-- count the same three ways.
		local data = world.run:project_data()
		local seen, ready = {}, 0
		for _, issue in ipairs(data.issues.issues) do
			t.equal(seen[issue.id], nil, issue.id .. " is listed once")
			seen[issue.id] = issue
			if issue.column == "ready" then
				ready += 1
			end
		end
		for _, issue in ipairs(data.issues.issues) do
			for _, on in ipairs(issue.waits_on) do
				t.equal(seen[on.id] ~= nil, true, "waits on a listed issue")
			end
			for _, blocked in ipairs(issue.blocks) do
				t.equal(seen[blocked.id] ~= nil, true, "blocks a listed issue")
			end
		end
		t.equal(data.ready, ready)
		t.equal(data.nav.detail, tostring(ready))
		local moved = {}
		for _, move in ipairs(data.issues.moves) do
			t.equal(moved[move.issue], nil, "one move an issue")
			moved[move.issue] = true
			t.equal(seen[move.issue] ~= nil, true, "a move is of a listed issue")
			t.equal(move.to ~= seen[move.issue].column, true, "no move to the column its issue is in")
		end
		-- A start is reserved only while one is under way.
		if #world.under_way == 0 then
			for key in pairs(store) do
				t.equal(string.sub(key, 1, 9) ~= "starting/", true, "no start is left under way: " .. key)
			end
		end
	end,
}, { cases = 60 })
