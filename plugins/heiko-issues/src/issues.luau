-- A project's issues in the plugin's store (ADR 0048, ADR 0075), and
-- every change the tools, the hooks and the person make to them. Each
-- issue is one key, `issue/<id>`, its links and its runs with it, so a
-- change is one write; an id once used is kept under `retired/<id>` when
-- its issue goes, so it never comes back. A move a run proposes waits
-- under `move/<issue id>`, one an issue, until the person confirms or
-- refuses it. A change that fails raises its error, and the hook's
-- store keeps none of what it wrote.
--
-- An issue's column changes in `issues.started` (a run starts on a
-- Ready issue), `issues.open` (a run's agent opens its issue, or joins
-- a Ready one), `issues.confirm` (the person confirms a proposed move),
-- `issues.landed` (shipping PRs moves to In review; merging PRs with
-- all criteria checked moves to Done), and `issues.triage` (the person
-- moves it by hand, ADR 0079).

local graph = require("graph")
local heiko = require("heiko")

local issues = {}

local PREFIX = "issue/"
local RETIRED = "retired/"
local MOVE = "move/"

-- How long a title may be, in characters: one the person saved for
-- later, cut from what they wrote, or one a run's agent wrote.
issues.TITLE = 80

-- Every issue, by id.
function issues.all(store)
	local out = {}
	for _, kept in ipairs(store.list(PREFIX)) do
		out[kept.value.id] = kept.value
	end
	return out
end

-- The moves that wait for the person, oldest first.
function issues.moves(store)
	local out = {}
	for _, kept in ipairs(store.list(MOVE)) do
		table.insert(out, kept.value)
	end
	table.sort(out, function(a, b)
		return a.n < b.n
	end)
	return out
end

-- Every id there is or was.
local function taken(store, all)
	local out = {}
	for id in pairs(all) do
		out[id] = true
	end
	for _, kept in ipairs(store.list(RETIRED)) do
		out[string.sub(kept.key, #RETIRED + 1)] = true
	end
	return out
end

local function fail(text)
	error(text, 0)
end

-- `id`'s issue in `all`, or an error saying there is none.
local function find(all, id)
	if type(id) ~= "string" then
		fail("name the issue by its id, such as is-4e1b")
	end
	local issue = all[id]
	if not issue then
		fail("there is no issue " .. id)
	end
	return issue
end
issues.find = find

local function save(store, issue, now)
	issue.updated = now
	store.put(PREFIX .. issue.id, issue)
end

local opt = heiko.values.opt

-- `P0` to `P4`, or 0 to 4, as a number; nil for nil/json.null.
function issues.priority(value)
	value = opt(value)
	if value == nil then
		return nil
	end
	local n = tonumber(value) or tonumber(string.match(tostring(value), "^[Pp](%d)$"))
	if n == nil or n ~= math.floor(n) or n < 0 or n > 4 then
		fail("a priority is P0 (drop everything) to P4 (some day), not " .. tostring(value))
	end
	return n
end

local function kind(value)
	value = opt(value)
	if value == nil then
		return nil
	end
	if not graph.TYPES[value] then
		fail("a type is bug, feature, task, epic or chore, not " .. tostring(value))
	end
	return value
end

local function strings(value, what)
	value = opt(value)
	if value == nil then
		return nil
	end
	if type(value) ~= "table" then
		fail(what .. " are a list of texts")
	end
	local out = array({})
	for _, item in ipairs(value) do
		if type(item) ~= "string" or item == "" then
			fail(what .. " are a list of texts")
		end
		table.insert(out, item)
	end
	return out
end

local function criteria(value)
	local texts = strings(value, "criteria")
	if texts == nil then
		return nil
	end
	local out = array({})
	for _, text in ipairs(texts) do
		table.insert(out, { text = text, done = false })
	end
	return out
end

-- What a text the person wrote makes of an issue: its title, the first
-- line that says something, on one line and cut to `issues.TITLE`
-- characters; and its description, the lines after it, or the whole
-- text when the title was cut. A text that says nothing gives no title.
function issues.split(text)
	if type(text) ~= "string" then
		return nil, ""
	end
	local rows = heiko.text.lines(text)
	local at, first
	for n, row in ipairs(rows) do
		local line = heiko.text.one_line(row)
		if line ~= "" then
			at, first = n, line
			break
		end
	end
	if first == nil then
		return nil, ""
	end
	local title = heiko.text.cut(first, issues.TITLE)
	if title ~= first then
		return title, heiko.text.trim(text)
	end
	local rest = {}
	for n = at + 1, #rows do
		table.insert(rest, rows[n])
	end
	return title, heiko.text.trim(table.concat(rest, "\n"))
end

-- Takes a column's own fields from `issue` as it leaves it for `column`,
-- and what the person declined of it.
local function place(issue, column)
	if issue.column == column then
		return
	end
	if issue.column == "done" then
		issue.closed = nil
		issue.close_reason = nil
	end
	if issue.column == "blocked" then
		issue.blocked = nil
	end
	issue.column = column
	issue.declined = nil
end

-- Drops each move that has nothing left to ask: its issue is gone or
-- shows in its column already, or the issue it was to wait on is gone
-- or Done, or the link it was to take away is.
function issues.settle(store)
	local all = issues.all(store)
	for _, move in ipairs(issues.moves(store)) do
		local issue = all[move.issue]
		local keep = issue ~= nil and graph.shown(all, issue.id) ~= move.to
		if keep and move.on ~= nil then
			local on = all[move.on]
			local linked = false
			for _, by in ipairs(graph.links(issue, "blocks")) do
				linked = linked or by == move.on
			end
			if move.unlink then
				keep = linked
			else
				keep = on ~= nil and on.column ~= "done"
			end
		end
		if not keep then
			store.delete(MOVE .. move.issue)
		end
	end
end

-- A new issue from `args`: `{ title, description?, type?, priority?,
-- labels?, criteria?, parent?, found_while?, blocked_by? }`, made at
-- `now`. A child of an epic takes its id after the epic's. `born` says
-- who made it and where it starts: `{ maker?, made_in?, column?, runs?,
-- id? }`: the person, in Ready, with no run, unless it says; `id` is
-- for an issue whose id is known already (an import, a fixture).
function issues.create(store, now, args, born)
	born = born or {}
	local title = opt(args.title)
	if type(title) ~= "string" or heiko.text.trim(title) == "" then
		fail("an issue needs its title")
	end
	local all = issues.all(store)
	local ids = taken(store, all)
	local links = array({})
	local parent = opt(args.parent)
	local id = born.id
	if id ~= nil and ids[id] then
		fail("there is an issue " .. id .. " already")
	end
	if parent ~= nil then
		local epic = find(all, parent)
		if epic.type ~= "epic" then
			fail(epic.id .. " is a " .. epic.type .. ", not an epic")
		end
		id = id or graph.child_id(ids, epic.id)
		table.insert(links, { id = epic.id, kind = "parent" })
	else
		id = id or graph.new_id(ids, title .. "\n" .. tostring(now))
	end
	local found_while = opt(args.found_while)
	if found_while ~= nil then
		table.insert(links, { id = find(all, found_while).id, kind = "found_while" })
	end
	local seen = {}
	for _, by in ipairs(strings(args.blocked_by, "blockers") or {}) do
		if not seen[by] then
			seen[by] = true
			table.insert(links, { id = find(all, by).id, kind = "blocks" })
		end
	end
	local desc = opt(args.description)
	local runs = array({})
	for _, run in ipairs(born.runs or {}) do
		table.insert(runs, run)
	end
	local issue = {
		id = id,
		title = title,
		description = type(desc) == "string" and desc or "",
		criteria = criteria(args.criteria) or array({}),
		type = kind(args.type) or "task",
		priority = issues.priority(args.priority) or 2,
		column = born.column or "ready",
		maker = born.maker or "person",
		made_in = born.made_in,
		runs = runs,
		labels = strings(args.labels, "labels") or array({}),
		comments = array({}),
		links = links,
		created = now,
	}
	save(store, issue, now)
	return issue
end

-- Changes `args.id`'s title, description, type, priority, labels or
-- criteria. Its column is not a field: a run proposes a move.
function issues.update(store, now, args)
	local all = issues.all(store)
	local issue = find(all, args.id)
	local title = opt(args.title)
	if title ~= nil then
		if type(title) ~= "string" or heiko.text.trim(title) == "" then
			fail("a title is a text")
		end
		issue.title = title
	end
	local desc = opt(args.description)
	if desc ~= nil then
		issue.description = tostring(desc)
	end
	issue.type = kind(args.type) or issue.type
	issue.priority = issues.priority(args.priority) or issue.priority
	issue.labels = strings(args.labels, "labels") or issue.labels
	if opt(args.criteria) ~= nil then
		issue.criteria = criteria(args.criteria)
	end
	save(store, issue, now)
	return issue
end

-- Puts back the fields `was` had on its issue, if it is still there:
-- never its column, its runs, its maker or its links.
function issues.restore(store, now, was)
	local issue = issues.all(store)[was.id]
	if issue == nil then
		return nil
	end
	for _, field in ipairs({ "title", "description", "type", "priority", "labels", "criteria" }) do
		if was[field] ~= nil then
			issue[field] = was[field]
		end
	end
	save(store, issue, now)
	return issue
end

-- The issue `run` works on: the one whose runs hold it, the newest if
-- several do. Nil when it has none.
function issues.of_run(all, run)
	local found
	for id, issue in pairs(all) do
		for _, other in ipairs(issue.runs or {}) do
			if other == run then
				local best = found and all[found]
				if best == nil or issue.created > best.created or (issue.created == best.created and id > found) then
					found = id
				end
			end
		end
	end
	return found
end

-- `run` joins `id`'s issue in `all`: a Ready issue that waits on
-- nothing moves to In progress as a run joins it, the one move that
-- needs no proposal.
local function join(store, now, all, run, id)
	local issue = all[id]
	issue.runs = issue.runs or array({})
	table.insert(issue.runs, run)
	if graph.shown(all, id) == "ready" then
		place(issue, "in_progress")
	end
	save(store, issue, now)
	issues.settle(store)
end

-- A run started (ADR 0075): `input` is `{ run, issue?, parent?, text? }`.
-- A fork joins the issue of the run it came from; a run that names an
-- issue there is joins it; any other starts with no issue, and its
-- agent opens one once its work turns to changing code (`issues.open`).
-- Gives the issue's id, or nil; the same for the same run, however
-- often, and the issue its agent opened by then.
function issues.started(store, now, input)
	local run = opt(input.run)
	if type(run) ~= "string" or run == "" then
		fail("a run that starts has its id")
	end
	local all = issues.all(store)
	local had = issues.of_run(all, run)
	if had ~= nil then
		return had
	end
	local id
	local parent = opt(input.parent)
	if type(parent) == "string" then
		id = issues.of_run(all, parent)
	end
	local named = opt(input.issue)
	if id == nil and type(named) == "string" and all[named] ~= nil then
		id = named
	end
	if id == nil then
		return nil
	end
	join(store, now, all, run, id)
	return id
end

-- The run `run`'s agent opens the run's issue, as its work turns to
-- changing code: `args` is `{ id? }` to join an issue there is, or
-- `issue_create`'s fields to make one, the agent's, made in this run,
-- In progress, with the run as its run. A run has one issue: one that
-- has it already opens none, and a Done issue is joined by no run.
-- Gives the issue.
function issues.open(store, now, run, args)
	local all = issues.all(store)
	local had = issues.of_run(all, run)
	if had ~= nil then
		fail("this run works on " .. had .. " already")
	end
	local id = opt(args.id)
	if id ~= nil then
		local issue = find(all, id)
		if issue.column == "done" then
			fail(id .. " is done: open a new issue for this work")
		end
		join(store, now, all, run, id)
		return issues.all(store)[id]
	end
	return issues.create(store, now, args, {
		maker = "agent",
		made_in = run,
		column = "in_progress",
		runs = { run },
	})
end

-- Whether `issue` has a `blocks` link from `on`.
local function waits_on(issue, on)
	for _, by in ipairs(graph.links(issue, "blocks")) do
		if by == on then
			return true
		end
	end
	return false
end

-- A run proposes a move of `ask.issue` to the column `ask.to`: `{ issue,
-- to, run?, title, line, reason?, on?, blocked?, unlink?, again? }`.
-- `reason` is why it is Done; `on` the issue it would wait on (or stop
-- waiting on, with `unlink`), `blocked` what else it would wait on.
-- Nothing moves: the move waits for the person, in place of one that
-- waited for the issue. Gives the move; or nil and why none was made:
-- the issue shows there already, or the person refused the same from
-- this run and nothing changed since (`again` asks all the same).
function issues.propose(store, now, ask)
	local all = issues.all(store)
	local issue = find(all, ask.issue)
	local to = ask.to
	if not graph.TITLES[to] then
		fail("there is no column `" .. tostring(to) .. "`")
	end
	if graph.shown(all, issue.id) == to then
		return nil, issue.id .. " is in " .. graph.TITLES[to] .. " already"
	end
	if to == "done" then
		local ok, why = graph.may_close(all, issue.id)
		if not ok then
			fail(why)
		end
	end
	if ask.on ~= nil then
		local on = find(all, ask.on)
		if ask.unlink then
			if not waits_on(issue, on.id) then
				fail(issue.id .. " does not wait on " .. on.id)
			end
		else
			if on.column == "done" then
				fail(on.id .. " is done: " .. issue.id .. " has nothing to wait for")
			end
			if not waits_on(issue, on.id) then
				local ok, why = graph.may_block(all, on.id, issue.id)
				if not ok then
					fail(why)
				end
			end
		end
	end
	local what = ask.on or ask.blocked
	local declined = issue.declined
	if declined ~= nil and not ask.again then
		if declined.run == (ask.run or "") and declined.to == to and declined.what == what then
			return nil, "the person left " .. issue.id .. " in " .. graph.TITLES[graph.shown(all, issue.id)]
		end
	end
	if ask.again and declined ~= nil then
		issue.declined = nil
		store.put(PREFIX .. issue.id, issue)
	end
	local n = (store.get("moves") or 0) + 1
	store.put("moves", n)
	local move = {
		id = "mv-" .. n,
		n = n,
		at = now,
		issue = issue.id,
		run = ask.run,
		to = to,
		title = ask.title,
		line = ask.line,
		reason = ask.reason,
		on = ask.on,
		blocked = ask.blocked,
		unlink = ask.unlink and true or nil,
	}
	store.put(MOVE .. issue.id, move)
	return move
end

-- The move `id` that waits, or nil.
local function waiting(store, id)
	for _, move in ipairs(issues.moves(store)) do
		if move.id == id then
			return move
		end
	end
	return nil
end

-- The person confirms the move `id`: its issue goes to the move's
-- column. To wait on an issue is to be Ready with a link to it, so it
-- shows Ready again once that issue is Done. A move that is gone (it
-- was answered elsewhere, or a newer one took its place) changes
-- nothing. Gives the issue, or nil.
function issues.confirm(store, now, id)
	local move = waiting(store, id)
	if move == nil then
		return nil
	end
	local all = issues.all(store)
	local issue = find(all, move.issue)
	if move.to == "done" then
		local ok, why = graph.may_close(all, issue.id)
		if not ok then
			fail(why)
		end
		place(issue, "done")
		issue.closed = now
		issue.close_reason = move.reason or move.title
	elseif move.on ~= nil and move.unlink then
		local kept = array({})
		for _, link in ipairs(issue.links) do
			if not (link.kind == "blocks" and link.id == move.on) then
				table.insert(kept, link)
			end
		end
		issue.links = kept
	elseif move.on ~= nil then
		if not waits_on(issue, move.on) then
			local ok, why = graph.may_block(all, move.on, issue.id)
			if not ok then
				fail(why)
			end
			table.insert(issue.links, { id = move.on, kind = "blocks" })
		end
		place(issue, "ready")
	else
		place(issue, move.to)
		if move.to == "blocked" then
			issue.blocked = move.blocked or "something outside heiko"
		end
	end
	save(store, issue, now)
	store.delete(MOVE .. issue.id)
	issues.settle(store)
	return issue
end

-- The person refuses the move `id`: it goes, and nothing else changes
-- but a note on its issue of what was declined, so the same run does
-- not ask the same again. Gives the issue, or nil when the move is gone.
function issues.refuse(store, now, id)
	local move = waiting(store, id)
	if move == nil then
		return nil
	end
	store.delete(MOVE .. move.issue)
	local issue = issues.all(store)[move.issue]
	if issue == nil then
		return nil
	end
	issue.declined = { run = move.run or "", to = move.to, what = move.on or move.blocked }
	-- Not a change to the issue: its `updated` stays.
	store.put(PREFIX .. issue.id, issue)
	return issue
end

-- The columns the person may move `id` to by hand, with no run (ADR
-- 0079), in the order the issue's page offers them: Done from any
-- column but Done (an epic once its children are), Ready from any
-- column but Ready, and Blocked from Ready, In progress or In review.
-- In progress and In review are a run's: a run starting, or one
-- proposing, puts an issue there.
function issues.triage_moves(all, id)
	local issue = find(all, id)
	local out = {}
	if issue.column ~= "ready" then
		table.insert(out, "ready")
	end
	if issue.column ~= "blocked" and issue.column ~= "done" then
		table.insert(out, "blocked")
	end
	if issue.column ~= "done" and graph.may_close(all, id) then
		table.insert(out, "done")
	end
	return out
end

-- The person moves `id` to `to` by hand (ADR 0079): `reason` is why it
-- is Done or what it waits for. A move a run proposed for it is
-- answered by this one, and goes. Refuses a move `triage_moves` does
-- not offer. Gives the issue.
function issues.triage(store, now, id, to, reason)
	local all = issues.all(store)
	local issue = find(all, id)
	if not graph.TITLES[to] then
		fail("there is no column `" .. tostring(to) .. "`")
	end
	if table.find(issues.triage_moves(all, id), to) == nil then
		if to == "done" and issue.column ~= "done" then
			local _, why = graph.may_close(all, id)
			fail(why)
		end
		fail(id .. " cannot be moved to " .. graph.TITLES[to] .. " by hand from " .. graph.TITLES[issue.column])
	end
	reason = opt(reason)
	if type(reason) == "string" then
		reason = heiko.text.trim(reason)
		if reason == "" then
			reason = nil
		end
	else
		reason = nil
	end
	place(issue, to)
	if to == "done" then
		issue.closed = now
		issue.close_reason = reason or "Closed by the person"
	elseif to == "blocked" then
		issue.blocked = reason or "something outside heiko"
	end
	save(store, issue, now)
	store.delete(MOVE .. issue.id)
	issues.settle(store)
	return issue
end

-- Checks, or unchecks, criterion `at` (from 1) of `id`.
function issues.check(store, now, id, at, done)
	local issue = find(issues.all(store), id)
	local criterion = (issue.criteria or {})[tonumber(at) or 0]
	if not criterion then
		fail(id .. " has " .. #(issue.criteria or {}) .. " criteria; there is no " .. tostring(at))
	end
	criterion.done = done ~= false
	save(store, issue, now)
	return issue
end

-- What a link from `id` of `kind` to `on`, added or taken away, would
-- do to the column `id` shows in: nil when it stays, else the column
-- it would show in. Only a `blocks` link moves anything: it makes a
-- Ready issue wait, or lets one that waits on nothing else be Ready.
function issues.link_moves(all, id, kind, on, remove)
	if kind ~= "blocks" then
		return nil
	end
	local issue, other = find(all, id), find(all, on)
	if issue.column ~= "ready" then
		return nil
	end
	local open = graph.blockers(all, id)
	if remove then
		if #open == 1 and open[1] == on then
			return "ready"
		end
		return nil
	end
	if #open == 0 and other.column ~= "done" and not waits_on(issue, on) and on ~= id then
		return "blocked"
	end
	return nil
end

-- Adds a link from `id` of `kind` to `on`, or takes it away: `blocks`,
-- `on` blocks `id`; `parent`, `on` is the epic over `id`; `found_while`,
-- `id` was found while `on` was worked; `related`. A `blocks` link that
-- closes a cycle is refused, with the cycle.
function issues.link(store, now, id, kind, on, remove)
	if not graph.KINDS[kind] then
		fail("a link is blocks, parent, found_while or related, not " .. tostring(kind))
	end
	local all = issues.all(store)
	local issue = find(all, id)
	local other = find(all, on)
	local at
	for n, link in ipairs(issue.links) do
		if link.id == on and link.kind == kind then
			at = n
		end
	end
	if remove then
		if not at then
			fail(id .. " has no " .. kind .. " link to " .. on)
		end
		table.remove(issue.links, at)
	elseif not at then
		if kind == "blocks" then
			local ok, why = graph.may_block(all, on, id)
			if not ok then
				fail(why)
			end
		elseif kind == "parent" then
			if other.type ~= "epic" then
				fail(on .. " is a " .. other.type .. ", not an epic")
			end
			if #graph.links(issue, "parent") > 0 then
				fail(id .. " has an epic already")
			end
		elseif on == id then
			fail("an issue links to another")
		end
		table.insert(issue.links, { id = on, kind = kind })
	end
	save(store, issue, now)
	issues.settle(store)
	return issue
end

function issues.comment(store, now, id, text, by)
	if type(text) ~= "string" or text == "" then
		fail("a comment is a text")
	end
	local issue = find(issues.all(store), id)
	table.insert(issue.comments, { at = now, by = by, text = text })
	save(store, issue, now)
	return issue
end

local function parse_github_ref(args)
	local repo = opt(args.repo)
	local number = opt(args.number)
	local ref = opt(args.ref)
	if type(ref) == "string" then
		ref = heiko.text.trim(ref)
		local url_repo, url_num = string.match(ref, "^https?://[^/]+/([^/%s#]+/[^/%s#]+)/issues/(%d+)/?$")
		if url_repo then
			repo = url_repo
			number = tonumber(url_num)
		else
			local r, n = string.match(ref, "^([^/%s#]+/[^/%s#]+)#(%d+)$")
			if r then
				repo = r
				number = tonumber(n)
			end
		end
	end
	if type(repo) ~= "string" or not string.match(repo, "^[^/%s#]+/[^/%s#]+$") then
		fail("name a GitHub repository as owner/repo, such as owner/repo#42")
	end
	local n = tonumber(number)
	if n == nil or n ~= math.floor(n) or n < 1 then
		fail("a GitHub issue number is a positive integer")
	end
	return repo, n
end

-- Links or unlinks an external GitHub Issue (`owner/repo#number`) on
-- `args.id` (ADR 0077). Gives `issue, repo, number`.
function issues.link_github(store, now, args)
	local all = issues.all(store)
	local issue = find(all, args.id)
	local repo, number = parse_github_ref(args)
	local kept = array({})
	local found
	for _, existing in ipairs(issue.github_issues or {}) do
		if existing.repo == repo and existing.number == number then
			found = existing
		else
			table.insert(kept, existing)
		end
	end
	if args.remove == true then
		if not found then
			fail(issue.id .. " is not linked to " .. repo .. "#" .. number)
		end
		issue.github_issues = #kept > 0 and kept or nil
		save(store, issue, now)
		return issue, repo, number
	end
	local raw_title = opt(args.title)
	local title = type(raw_title) == "string" and heiko.text.one_line(raw_title) or (found and found.title or "")
	local raw_url = opt(args.url)
	local url = (type(raw_url) == "string" and raw_url ~= "") and raw_url
		or (found and found.url)
		or ("https://github.com/" .. repo .. "/issues/" .. number)
	local next_list = array({})
	local replaced = false
	for _, existing in ipairs(issue.github_issues or {}) do
		if existing.repo == repo and existing.number == number then
			table.insert(next_list, { repo = repo, number = number, title = title, url = url })
			replaced = true
		else
			table.insert(next_list, existing)
		end
	end
	if not replaced then
		table.insert(next_list, { repo = repo, number = number, title = title, url = url })
	end
	issue.github_issues = next_list
	save(store, issue, now)
	return issue, repo, number
end

local function upsert_prs(issue, prs)
	local list = array({})
	for _, existing in ipairs(issue.prs or {}) do
		table.insert(list, table.clone(existing))
	end
	local touched = false
	for _, pr in ipairs(prs or {}) do
		local repo = type(pr) == "table" and tostring(pr.repo or "") or ""
		local number = type(pr) == "table" and math.floor(tonumber(pr.number) or 0) or 0
		if repo ~= "" and number > 0 then
			touched = true
			local at
			for i, existing in ipairs(list) do
				if existing.repo == repo and existing.number == number then
					at = i
					break
				end
			end
			local prev = at and list[at] or {}
			local entry = {
				repo = repo,
				number = number,
				url = (type(pr.url) == "string" and pr.url ~= "") and pr.url or (prev.url or ""),
				state = (type(pr.state) == "string" and pr.state ~= "") and pr.state or (prev.state or "open"),
				checks = (type(pr.checks) == "string" and pr.checks ~= "") and pr.checks or (prev.checks or "none"),
				review = (type(pr.review) == "string" and pr.review ~= "") and pr.review or (prev.review or "none"),
			}
			if at then
				list[at] = entry
			else
				table.insert(list, entry)
			end
		end
	end
	if touched then
		issue.prs = list
	end
	return touched
end

-- Applies a host `run_landed` event (`{ run, repos, prs?, stage? }`) to
-- the issue `input.run` works on (ADR 0077). Returns true when store
-- state changed so callers bump `rev`.
function issues.landed(store, now, input, listed)
	local all = issues.all(store)
	local id = issues.of_run(all, opt(input.run))
	if id == nil then
		return false
	end
	local issue = all[id]
	local changed = upsert_prs(issue, opt(input.prs))
	local stage = opt(input.stage)
	if stage == "shipped" then
		if issue.column == "ready" or issue.column == "in_progress" then
			place(issue, "in_review")
			changed = true
		end
		if changed then
			save(store, issue, now)
			issues.settle(store)
		end
		return changed
	end
	if stage == "updated" then
		if changed then
			save(store, issue, now)
		end
		return changed
	end
	if stage == "merged" then
		if #(opt(input.prs) or {}) == 0 and #(issue.prs or {}) > 0 then
			for _, pr in ipairs(issue.prs) do
				if pr.state == "open" or pr.state == "draft" then
					pr.state = "merged"
					changed = true
				end
			end
		end
		if issue.column ~= "done" and graph.may_close(all, id) then
			local done, total = graph.checked(issue)
			local where = listed(opt(input.repos) or {})
			local title = where ~= "" and ("Merged in " .. where) or "Merged"
			if done == total then
				place(issue, "done")
				issue.closed = now
				issue.close_reason = title
				save(store, issue, now)
				store.delete(MOVE .. issue.id)
				issues.settle(store)
				return true
			end
			if changed then
				save(store, issue, now)
			end
			local move = issues.propose(store, now, {
				issue = id,
				to = "done",
				run = input.run,
				title = title,
				line = "Merged. Move " .. id .. " to Done?",
				reason = title,
				again = true,
			})
			return changed or move ~= nil
		end
		if changed then
			save(store, issue, now)
		end
		return changed
	end
	if changed then
		save(store, issue, now)
	end
	if issue.column == "done" or not graph.may_close(all, id) then
		return changed
	end
	local where = listed(opt(input.repos) or {})
	local title = where ~= "" and ("Landed in " .. where) or "Landed"
	local move = issues.propose(store, now, {
		issue = id,
		to = "done",
		run = input.run,
		title = title,
		line = "Landed. Move " .. id .. " to Done?",
		reason = title,
		-- A landing is news: it asks even where the person refused before.
		again = true,
	})
	return changed or move ~= nil
end

-- Deletes `id`: its id is kept as used, and links to it and the move
-- that waited for it go. An issue a run works on stays: the run would
-- have none.
function issues.delete(store, now, id)
	local all = issues.all(store)
	local gone = find(all, id)
	if #(gone.runs or {}) > 0 then
		fail(id .. " has runs: it stays")
	end
	for _, issue in pairs(all) do
		local kept = array({})
		for _, link in ipairs(issue.links) do
			if link.id ~= id then
				table.insert(kept, link)
			end
		end
		if #kept ~= #issue.links then
			issue.links = kept
			save(store, issue, now)
		end
	end
	store.delete(PREFIX .. id)
	store.delete(MOVE .. id)
	store.put(RETIRED .. id, true)
	issues.settle(store)
end

-- Every issue in `imported` put in the store, in place of one with its
-- id; gives how many. A run stays with the issue that has it here: an
-- imported issue brings only the runs no other issue holds.
function issues.import(store, now, imported)
	local held = {}
	for id, issue in pairs(issues.all(store)) do
		if imported[id] == nil then
			for _, run in ipairs(issue.runs or {}) do
				held[run] = true
			end
		end
	end
	local ids = graph.ids(imported)
	for _, id in ipairs(ids) do
		local issue = imported[id]
		local runs = array({})
		for _, run in ipairs(issue.runs or {}) do
			if not held[run] then
				held[run] = true
				table.insert(runs, run)
			end
		end
		issue.runs = runs
		store.put(PREFIX .. issue.id, issue)
	end
	issues.settle(store)
	return #ids
end

-- The issues whose title, description or comments hold `text`, any case.
function issues.search(all, text)
	local needle = string.lower(tostring(text or ""))
	local out = {}
	for id, issue in pairs(all) do
		local hay = { issue.title, issue.description or "" }
		for _, comment in ipairs(issue.comments or {}) do
			table.insert(hay, comment.text)
		end
		if string.find(string.lower(table.concat(hay, "\n")), needle, 1, true) then
			table.insert(out, id)
		end
	end
	return graph.by_priority(all, out)
end

-- The filters the board offers, and what each keeps.
issues.FILTERS = {
	{ id = "p0", label = "P0" },
	{ id = "bugs", label = "Bugs" },
	{ id = "done", label = "All done" },
}

-- `ids` as `{ id, title }`, in order.
local function named(all, ids)
	local out = array({})
	for _, id in ipairs(ids) do
		table.insert(out, { id = id, title = all[id].title })
	end
	return out
end

-- What a button that moves an issue by hand says, by the column it
-- moves it to.
local TRIAGE_LABEL = {
	ready = function(issue)
		if issue.column == "done" then
			return "Reopen"
		elseif issue.column == "blocked" then
			return "Unblock"
		end
		return "Back to Ready"
	end,
	blocked = function()
		return "Block"
	end,
	done = function()
		return "Close"
	end,
}

-- The book (ADR 0075): every issue, by the column it shows in, and the
-- moves that wait for the person, as data heiko draws the board, the
-- list, an issue's page and a proposed move from, here and on a phone.
function issues.book(store, now)
	local all = issues.all(store)
	local today = now - now % 86400
	local listed = array({})
	for _, column in ipairs(graph.COLUMNS) do
		for _, id in ipairs(graph.in_column(all, column.id)) do
			local issue = all[id]
			local tags = array({})
			if issue.priority == 0 then
				table.insert(tags, "p0")
			end
			if issue.type == "bug" then
				table.insert(tags, "bugs")
			end
			table.insert(tags, "done")
			local runs = array({})
			for _, run in ipairs(issue.runs or {}) do
				table.insert(runs, run)
			end
			local prs = nil
			if #(issue.prs or {}) > 0 then
				prs = array({})
				for _, pr in ipairs(issue.prs) do
					table.insert(prs, {
						repo = pr.repo,
						number = pr.number,
						url = pr.url or "",
						state = pr.state or "open",
						checks = pr.checks or "none",
						review = pr.review or "none",
					})
				end
			end
			local github_issues = nil
			if #(issue.github_issues or {}) > 0 then
				github_issues = array({})
				for _, gh in ipairs(issue.github_issues) do
					table.insert(github_issues, {
						repo = gh.repo,
						number = gh.number,
						title = gh.title or "",
						url = gh.url or "",
					})
				end
			end
			-- What the person may do with it by hand, with no run.
			local triage = array({})
			for _, to in ipairs(issues.triage_moves(all, id)) do
				table.insert(triage, {
					label = TRIAGE_LABEL[to](issue),
					action = "triage",
					args = { issue = id, to = to },
				})
			end
			table.insert(listed, {
				id = id,
				title = issue.title,
				description = issue.description or "",
				column = column.id,
				priority = "P" .. issue.priority,
				maker = issue.maker or "person",
				made_in = issue.made_in,
				created = issue.created,
				runs = runs,
				waits_on = named(all, graph.blockers(all, id)),
				blocks = named(all, issue.column ~= "done" and graph.blocking(all, id) or {}),
				blocked = issue.blocked,
				tags = tags,
				prs = prs,
				github_issues = github_issues,
				triage = triage,
				-- A Done issue from before today shows only through "All done".
				shown_by = (column.id == "done" and (issue.closed or 0) < today) and "done" or nil,
			})
		end
	end
	local moves = array({})
	for _, move in ipairs(issues.moves(store)) do
		local issue = all[move.issue]
		if issue ~= nil then
			table.insert(moves, {
				id = move.id,
				issue = move.issue,
				run = move.run,
				to = move.to,
				title = move.title,
				line = move.line,
				confirm = { label = "Move to " .. graph.TITLES[move.to], action = "confirm", args = { move = move.id } },
				refuse = {
					label = "Leave in " .. graph.TITLES[graph.shown(all, issue.id)],
					action = "refuse",
					args = { move = move.id },
				},
			})
		end
	end
	local columns, filters = array({}), array({})
	for _, column in ipairs(graph.COLUMNS) do
		table.insert(columns, { id = column.id, title = column.title })
	end
	for _, filter in ipairs(issues.FILTERS) do
		table.insert(filters, { id = filter.id, label = filter.label })
	end
	return {
		columns = columns,
		issues = listed,
		moves = moves,
		filters = filters,
		views = array({
			{ label = "Graph", page = "board", params = { view = "graph" } },
			{ label = "Beads", page = "board", params = { view = "beads" } },
		}),
		save = "save",
		edit = "edit",
		link_github = "link_github",
	}
end

return issues
