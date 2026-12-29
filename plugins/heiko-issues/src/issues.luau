-- One owner's issues in the plugin's store (ADR 0048, ADR 0075), and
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
-- `issues.published` (shipping PRs moves to In review; merging PRs with
-- all criteria checked moves to Done), and `issues.triage` (the person
-- moves it by hand, ADR 0079).

local graph = require("graph")
local heiko = require("heiko")
local issue_edit = require("issue_edit")

local issues = {}

local PREFIX = "issue/"
local ASSIGNMENT = "assignment/"
local PUBLICATION = "publication/"
local RETIRED = "retired/"
local MOVE = "move/"

-- How long a title may be, in characters: one the person saved for
-- later, cut from what they wrote, or one a run's agent wrote.
issues.TITLE = 80
issues.PRIORITIES = { "P0", "P1", "P2", "P3", "P4" }

-- Every issue, by id.
function issues.all(store)
	local out = {}
	for _, kept in ipairs(store.list(PREFIX)) do
		out[kept.value.id] = kept.value
	end
	return out
end

-- Read only the records that determine this issue's eligibility. The
-- board and the host use the same graph rules even after a blocker moves.
function issues.work_issue(store, id)
	local issue = store.get(PREFIX .. id)
	if not issue then return nil end
	local direct = { [id] = issue }
	for _, by in ipairs(graph.links(issue, "blocks")) do
		direct[by] = store.get(PREFIX .. by)
	end
	local criteria = array({})
	for _, criterion in ipairs(issue.criteria) do
		table.insert(criteria, criterion.text)
	end
	local eligibility
	if #issue.runs == 0 and graph.is_ready(direct, id) then
		eligibility = { state = "ready" }
	else
		local blockers = graph.blockers(direct, id)
		local active = issue.column == "in_progress" or issue.column == "in_review"
		eligibility = if active and #issue.runs == 1 and #blockers == 0
			then { state = "assigned", run = issue.runs[1] }
			else { state = "unavailable", runs = heiko.values.copy_list(issue.runs), blockers = array(blockers) }
	end
	return {
		id = issue.id,
		brief = { title = issue.title, description = issue.description, criteria = criteria },
		eligibility = eligibility,
	}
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
	if n == nil or n ~= math.floor(n) or n < 0 or n >= #issues.PRIORITIES then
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

-- The move that waits for `id`, or nil.
function issues.move_of(store, id)
	return store.get(MOVE .. id)
end

-- Whether `issue` has a `blocks` link from `on`.
local function waits_on(issue, on)
	return table.find(graph.links(issue, "blocks"), on) ~= nil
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
			if move.unlink then
				keep = waits_on(issue, move.on)
			else
				keep = on ~= nil and on.column ~= "done"
			end
		end
		if not keep then
			store.delete(MOVE .. move.issue)
		end
	end
end

-- The assignment and its entry on the issue share one transaction.
-- No session can join a second issue, including on a retried call.
function issues.of_run(store, run)
	return run and store.get(ASSIGNMENT .. run)
end

local function attach(store, issue, run)
	local had = issues.of_run(store, run)
	if had ~= nil then
		fail("this run works on " .. had .. " already")
	end
	store.put(ASSIGNMENT .. run, issue.id)
	table.insert(issue.runs, run)
end

-- A new issue from `args`: `{ title, description?, type?, priority?,
-- labels?, criteria?, parent?, found_while?, blocked_by? }`, made at
-- `now`. A child of an epic takes its id after the epic's. `born` says
-- who made it and where it starts: `{ maker?, made_in?, column?, run?,
-- id? }`: the person, in Ready, with no run, unless it says; `id` is
-- for an issue whose id is known already in a fixture.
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
		request = born.request,
		runs = array({}),
		labels = strings(args.labels, "labels") or array({}),
		comments = array({}),
		links = links,
		created = now,
	}
	if born.run then
		attach(store, issue, born.run)
	end
	save(store, issue, now)
	return issue
end

-- Changes `args.id`'s title, description, type, priority, labels or
-- criteria. Its column is not a field: a run proposes a move.
function issues.update(store, now, args)
	local all = issues.all(store)
	local issue = find(all, args.id)
	issue_edit.fields(issue, opt(args.title), opt(args.description), heiko.text.trim)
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

-- `run` joins `id`'s issue in `all`: a Ready issue that waits on
-- nothing moves to In progress as a run joins it, the one move that
-- needs no proposal.
local function join(store, now, all, run, id)
	local issue = all[id]
	attach(store, issue, run)
	if graph.shown(all, id) == "ready" then
		place(issue, "in_progress")
	end
	save(store, issue, now)
	issues.settle(store)
end

-- The host can replay the assignment after interruption. A retry
-- always returns the stored id, even after the issue has moved.
function issues.started(store, now, input)
	local run = opt(input.run)
	if type(run) ~= "string" or run == "" then
		fail("a run that starts has its id")
	end
	local had = issues.of_run(store, run)
	if had ~= nil then
		return had
	end
	local id = opt(input.issue)
	if id == nil then
		return nil
	end
	local all = issues.all(store)
	if all[id] == nil then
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
	local id = opt(args.id)
	if id ~= nil then
		local all = issues.all(store)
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
		run = run,
	})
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
	local next_list = array({})
	local found, at
	for i, existing in ipairs(issue.github_issues or {}) do
		if existing.repo == repo and existing.number == number then
			found, at = existing, i
		else
			table.insert(next_list, existing)
		end
	end
	if args.remove == true then
		if not found then
			fail(issue.id .. " is not linked to " .. repo .. "#" .. number)
		end
		issue.github_issues = #next_list > 0 and next_list or nil
		save(store, issue, now)
		return issue, repo, number
	end
	local raw_title = opt(args.title)
	local title = type(raw_title) == "string" and heiko.text.one_line(raw_title) or (found and found.title or "")
	local raw_url = opt(args.url)
	local url = (type(raw_url) == "string" and raw_url ~= "") and raw_url
		or (found and found.url)
		or ("https://github.com/" .. repo .. "/issues/" .. number)
	local entry = { repo = repo, number = number, title = title, url = url }
	if at then
		table.insert(next_list, at, entry)
	else
		table.insert(next_list, entry)
	end
	issue.github_issues = next_list
	save(store, issue, now)
	return issue, repo, number
end

-- An issue may span several sessions. Each receipt belongs to one of
-- them, and only the named pull can change.
local function same_pull(a, b)
	return a.repo == b.repo and a.number == b.number
end

local function record_pull(issue, previous, pr)
	local list = issue.prs or array({})
	for index, existing in ipairs(list) do
		if same_pull(existing, pr) then
			list[index] = pr
			return
		end
		-- The same session has now published its outstanding work.
		if previous and previous.state == "follow_up" and same_pull(existing, previous) then
			existing.state = "merged"
		end
	end
	table.insert(list, pr)
	issue.prs = list
end

local function pending_review(issue)
	for _, pr in ipairs(issue.prs or {}) do
		if pr.state == "open" or pr.state == "draft" or pr.state == "follow_up" then
			return true
		end
	end
	return false
end

local function unchanged(previous, change)
	if not previous then
		return false
	end
	if previous.kind == "bookmark" then
		return true
	end
	local a, b = previous.pr, change.pr
	return b and same_pull(a, b) and a.url == b.url and a.state == b.state
		and a.checks == b.checks and a.review == b.review
end

-- The host supplies one typed receipt. Replaying it cannot restore a
-- refused move, change an unrelated PR or close an issue twice.
function issues.published(store, now, input)
	local id = issues.of_run(store, input.run)
	if not id then
		return false
	end
	local key = PUBLICATION .. input.run
	local previous = store.get(key)
	local change = input.change
	if unchanged(previous, change) then
		return false
	end
	local all = issues.all(store)
	local issue = all[id]
	local verb, repo
	if change.kind == "bookmark" then
		verb, repo = "Bookmark saved", change.repo
	elseif change.kind == "pull" then
		local pr = change.pr
		local prior = previous and previous.pr
		record_pull(issue, prior, pr)
		if (not prior or not same_pull(prior, pr)) and (pr.state == "open" or pr.state == "draft") then
			if issue.column == "ready" or issue.column == "in_progress" then
				place(issue, "in_review")
			end
		end
		if pr.state == "merged" then
			verb, repo = "Merged", pr.repo
		end
		save(store, issue, now)
		issues.settle(store)
	else
		error("Unknown publication kind")
	end
	store.put(key, change)
	if not verb or issue.column == "done" or pending_review(issue) or not graph.may_close(all, id) then
		return true
	end
	local title = verb .. " in " .. repo
	local checked, total = graph.checked(issue)
	if change.kind == "pull" and checked == total then
		place(issue, "done")
		issue.closed = now
		issue.close_reason = title
		save(store, issue, now)
		store.delete(MOVE .. id)
		issues.settle(store)
	else
		issues.propose(store, now, {
			issue = id,
			to = "done",
			run = input.run,
			title = title,
			line = verb .. ". Move " .. id .. " to Done?",
			reason = title,
			again = true,
		})
	end
	return true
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

-- Formats linked GitHub issues for book/tool projections, or nil when empty.
function issues.format_github_issues(list)
	if #(list or {}) == 0 then
		return nil
	end
	local out = array({})
	for _, gh in ipairs(list) do
		table.insert(out, {
			repo = gh.repo,
			number = gh.number,
			title = gh.title or "",
			url = gh.url or "",
		})
	end
	return out
end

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
			local runs = heiko.values.copy_list(issue.runs)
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
				prs = issue.prs,
				github_issues = issues.format_github_issues(issue.github_issues),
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
		priorities = issues.PRIORITIES,
		save = "save",
		edit = "edit",
		link_github = "link_github",
	}
end

return issues
