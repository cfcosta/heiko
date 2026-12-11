-- The issues plugin by example (ADR 0048, ADR 0075): what its tools,
-- its actions and heiko's news of runs do, one case each. The whole
-- life, in any order, is tests/lifecycle.luau.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local beads = require("beads")
local issues = require("issues")

-- The JSONL a run's store exports.
local function beads_text(run)
	local all = {}
	for key, value in pairs(run.store) do
		if string.sub(key, 1, 6) == "issue/" then
			all[value.id] = value
		end
	end
	return beads.export(all)
end

local function ids(list)
	local out = {}
	for _, issue in ipairs(list) do
		table.insert(out, issue.id)
	end
	return out
end

-- The book a run's project gives heiko.
local function book(run)
	return run:project_data().issues
end

-- `id` as the book lists it.
local function listed(run, id)
	for _, issue in ipairs(book(run).issues) do
		if issue.id == id then
			return issue
		end
	end
	error("the book does not list " .. tostring(id), 0)
end

-- The move that waits for `id`, or nil.
local function move_of(run, id)
	for _, move in ipairs(book(run).moves) do
		if move.issue == id then
			return move
		end
	end
	return nil
end

-- The person confirms the move that waits for `id`.
local function confirm(run, id)
	local move = move_of(run, id)
	t.equal(move ~= nil, true, "a move waits for " .. id)
	run:action(move.confirm.action, move.confirm.args)
end

local function refuse(run, id)
	local move = move_of(run, id)
	t.equal(move ~= nil, true, "a move waits for " .. id)
	run:action(move.refuse.action, move.refuse.args)
end

-- The run `id`, in `run`'s project, opens its issue titled `title`: what
-- a run's agent does once its work turns to changing code. Gives its id.
local function open_in(run, id, title, description)
	return t.run({ id = id, store = run.store }):tool("issue_open", { title = title, description = description }).issue.id
end

-- `id` goes to Done as it does: a run proposes, the person confirms.
local function finish(run, id, reason)
	run:tool("issue_propose", { id = id, to = "done", reason = reason or "done" })
	confirm(run, id)
end

t.case("files issues, and what is ready is in Ready, unblocked and sorted", function()
	local run = t.run({ id = "r1", now = "2026-11-05T09:00:00Z" })
	local a = run:tool("issue_create", { title = "fix the sync", priority = "P1" }).issue.id
	-- Younger, but more pressing: it comes first.
	run:at("2026-11-05T10:00:00Z")
	local b = run:tool("issue_create", { title = "draw the board", priority = "P0" }).issue.id
	local c = run:tool("issue_create", { title = "write the docs", blocked_by = { a } }).issue
	t.equal(c.column, "blocked", "born waiting, it shows in Blocked")
	t.equal(ids(run:tool("issue_ready", {}).ready), { b, a })
	t.equal(ids(run:tool("issue_ready", { blocked = true }).blocked), { c.id })
	finish(run, a, "fixed")
	-- Its blocker Done, it shows Ready again: no move of its own.
	t.equal(ids(run:tool("issue_ready", {}).ready), { b, c.id })
end)

t.case("an issue the agent files is the agent's, made in its run, in Ready with no run", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "log it once" }).issue.id
	local issue = listed(run, id)
	t.equal({ issue.maker, issue.made_in, issue.column, issue.runs }, { "agent", "r1", "ready", {} })
	t.equal(run:tool("issue_show", { id = id }).issue.maker, "agent")
end)

t.case("the person's Save for later is a Ready issue of theirs, from what they wrote", function()
	local run = t.run({ id = "r1" })
	run:action("save", { text = "  Retry budget   per request \n\nCount retries per request, not per connection.\n" })
	local saved = book(run).issues[1]
	t.equal(saved.title, "Retry budget per request")
	t.equal(saved.description, "Count retries per request, not per connection.")
	t.equal({ saved.maker, saved.made_in, saved.column, saved.runs }, { "person", nil, "ready", {} })
	t.equal(string.match(saved.id, "^is%-%x%x%x%x") ~= nil, true, saved.id)
	t.errors(function()
		run:action("save", { text = " \n\t" })
	end, "say what the issue is")
	t.equal(#book(run).issues, 1)
end)

-- The hand moves `id`'s page offers, by the column each moves it to.
local function offered(run, id)
	local out = {}
	for _, button in ipairs(listed(run, id).triage) do
		out[button.args.to] = button.label
	end
	return out
end

t.case("the person edits an issue with no run, and no column moves", function()
	local run = t.run({ id = "person" })
	run:action("save", { text = "Retry budget\n\nCount retries." })
	local id = book(run).issues[1].id
	t.equal(book(run).edit, "edit", "the book names the edit action")
	run:action("edit", { issue = id, title = "Retry budget per request", description = "Per request, not per connection.", priority = "P0" })
	local issue = listed(run, id)
	t.equal({ issue.title, issue.description, issue.priority, issue.column, issue.runs }, { "Retry budget per request", "Per request, not per connection.", "P0", "ready", {} })
	-- A field left out stays as it was.
	run:action("edit", { issue = id, priority = "P3" })
	t.equal({ listed(run, id).title, listed(run, id).priority }, { "Retry budget per request", "P3" })
	t.errors(function()
		run:action("edit", { issue = id, title = "  " })
	end, "a title is a text")
	t.errors(function()
		run:action("edit", { issue = "is-nope", title = "x" })
	end, "there is no issue is-nope")
	t.equal(listed(run, id).title, "Retry budget per request")
end)

t.case("the person moves an issue by hand: block, unblock, close and reopen, with no run", function()
	local run = t.run({ id = "person", now = "2026-11-05T09:00:00Z" })
	run:action("save", { text = "Draw the board" })
	local id = book(run).issues[1].id
	t.equal(offered(run, id), { blocked = "Block", done = "Close" }, "a Ready issue")
	run:action("triage", { issue = id, to = "blocked", reason = "waits on the vendor" })
	t.equal(listed(run, id).column, "blocked")
	t.equal(run.store["issue/" .. id].blocked, "waits on the vendor")
	t.equal(offered(run, id), { ready = "Unblock", done = "Close" }, "a Blocked issue")
	run:action("triage", { issue = id, to = "ready" })
	t.equal({ listed(run, id).column, run.store["issue/" .. id].blocked }, { "ready", nil })
	run:action("triage", { issue = id, to = "done", reason = "" })
	t.equal(listed(run, id).column, "done")
	t.equal(run.store["issue/" .. id].close_reason, "Closed by the person")
	t.equal(offered(run, id), { ready = "Reopen" }, "a Done issue")
	run:action("triage", { issue = id, to = "ready" })
	t.equal({ listed(run, id).column, run.store["issue/" .. id].closed }, { "ready", nil })
end)

t.case("a hand move answers the move a run proposed, and one not offered is refused", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	local id = open_in(person, "r1", "fix it")
	local run = t.run({ id = "r1", store = store })
	run:tool("issue_propose", { to = "in_review", reason = "The tests pass." })
	t.equal(move_of(person, id) ~= nil, true, "a move waits")
	t.equal(offered(person, id), { ready = "Back to Ready", blocked = "Block", done = "Close" }, "an issue In progress")
	-- In progress and In review are a run's: never a hand move.
	t.errors(function()
		person:action("triage", { issue = id, to = "in_review" })
	end, "cannot be moved to In review by hand")
	t.equal({ listed(person, id).column, move_of(person, id) ~= nil }, { "in_progress", true })
	person:action("triage", { issue = id, to = "done", reason = "Shipped by hand." })
	t.equal(listed(person, id).column, "done")
	t.equal(move_of(person, id), nil, "the person's move answered the run's")
	t.equal(listed(person, id).runs, { "r1" }, "the run stays the issue's")
	t.errors(function()
		person:action("triage", { issue = id, to = "done" })
	end, "cannot be moved to Done by hand from Done")
end)

t.case("an epic is closed by hand only once its children are done", function()
	local run = t.run({ id = "person" })
	local epic = run:tool("issue_create", { title = "The epic", type = "epic" }).issue.id
	local child = run:tool("issue_create", { title = "A child", parent = epic }).issue.id
	t.equal(offered(run, epic).done, nil, "no Close while a child is open")
	t.errors(function()
		run:action("triage", { issue = epic, to = "done" })
	end, "children not done")
	run:action("triage", { issue = child, to = "done" })
	t.equal(offered(run, epic).done, "Close")
	run:action("triage", { issue = epic, to = "done" })
	t.equal(listed(run, epic).column, "done")
end)

t.case("a long first line is a title cut short, and the whole text is kept", function()
	local long = string.rep("word ", 40)
	local title, description = issues.split(long .. "\nmore")
	t.equal(utf8.len(title), issues.TITLE)
	t.ends_with(title, "…")
	t.equal(description, heiko.text.trim(long .. "\nmore"))
	t.equal({ issues.split("one line") }, { "one line", "" })
	t.equal({ issues.split("") }, { nil, "" })
end)

t.case("a run that starts on a Ready issue moves it to In progress at once", function()
	local run = t.run({ id = "r1" })
	run:action("save", { text = "fix it" })
	local id = book(run).issues[1].id
	t.equal(run:started({ run = "r2", issue = id, text = "Work on it." }), id)
	local issue = listed(run, id)
	t.equal({ issue.column, issue.runs }, { "in_progress", { "r2" } })
	-- A second run joins it; it is In progress already.
	t.equal(run:started({ run = "r3", issue = id, text = "Help." }), id)
	t.equal(listed(run, id).runs, { "r2", "r3" })
	-- Told of twice, a run is there once.
	t.equal(run:started({ run = "r2", issue = id, text = "Work on it." }), id)
	t.equal(listed(run, id).runs, { "r2", "r3" })
end)

t.case("a run that starts on an issue in any other column joins it where it is", function()
	local run = t.run({ id = "r1" })
	local blocker = run:tool("issue_create", { title = "first" }).issue.id
	local waits = run:tool("issue_create", { title = "second", blocked_by = { blocker } }).issue.id
	-- It waits on an issue not Done: in Ready, but not ready.
	run:started({ run = "r2", issue = waits, text = "Start anyway." })
	t.equal({ listed(run, waits).column, listed(run, waits).runs }, { "blocked", { "r2" } })
	run:started({ run = "r3", issue = blocker, text = "Go." })
	run:tool("issue_propose", { id = blocker, to = "in_review" })
	confirm(run, blocker)
	run:started({ run = "r4", issue = blocker, text = "Once more." })
	t.equal({ listed(run, blocker).column, listed(run, blocker).runs }, { "in_review", { "r3", "r4" } })
	finish(run, blocker)
	run:started({ run = "r5", issue = blocker, text = "After the fact." })
	t.equal({ listed(run, blocker).column, listed(run, blocker).runs }, { "done", { "r3", "r4", "r5" } })
end)

t.case("a run that names no issue starts with none, and makes none", function()
	local run = t.run({ id = "r1" })
	local asked = "Hey, I want you to do an audit of the last 24h of changes."
	t.equal(run:started({ run = "r2", text = asked }), nil)
	-- Nor does one that names an issue that is not there, or one asked nothing.
	t.equal(run:started({ run = "r3", issue = "is-gone", text = "Another thing." }), nil)
	t.equal(run:started({ run = "r4", text = "  \n" }), nil)
	t.equal(#book(run).issues, 0, "no issue is made")
	t.equal(run.store.rev, nil, "nothing was written")
	-- Asked again, as heiko does at each step's end: still none.
	t.equal(run:started({ run = "r2", text = "" }), nil)
end)

-- The person's case: a run that only reads makes no issue; once its
-- work turns to changing code, its agent opens one, and the run is its.
t.case("a run that only reads makes no issue, then opens one as it turns to editing", function()
	local store = {}
	local person = t.run({ id = "person", store = store, now = "2026-11-05T09:00:00Z" })
	person:action("save", { text = "Something for later" })
	local r1 = t.run({ id = "r1", store = store, now = "2026-11-05T09:05:00Z" })
	t.equal(r1:started({ run = "r1", text = "Why do retries pile up?" }), nil)
	-- It investigates: reads, searches, lists.
	t.equal(r1:tool("issue_show", {}).issue, nil)
	t.contains(r1:tool("issue_show", {}).none, "no issue yet")
	r1:tool("issue_search", { text = "retry" })
	r1:tool("issue_list", {})
	r1:tool("issue_ready", {})
	t.equal(#book(person).issues, 1, "reading makes no issue")
	t.equal(r1:view().band, nil, "no issue, no band")
	t.equal(r1:started({ run = "r1", text = "" }), nil, "asked again: none")
	-- It turns to changing code: one call makes its issue.
	local said = r1:tool("issue_open", { title = "Honor Retry-After", description = "The loop ignores the header: parse it, and wait that long." })
	local id = said.issue.id
	t.equal(said.line, "opened " .. id .. ": Honor Retry-After")
	local issue = listed(person, id)
	t.equal(
		{ issue.title, issue.description, issue.column, issue.maker, issue.made_in, issue.runs },
		{ "Honor Retry-After", "The loop ignores the header: parse it, and wait that long.", "in_progress", "agent", "r1", { "r1" } }
	)
	t.equal(#book(person).issues, 2, "exactly one issue was made")
	t.equal(r1:tool("issue_show", {}).issue.id, id)
	t.equal(r1:view().row, { line = id }, "the band and the row show it")
	-- heiko asks again: the run's issue now.
	t.equal(r1:started({ run = "r1", text = "" }), id)
	-- A run has one issue.
	t.errors(function()
		r1:tool("issue_open", { title = "Another" })
	end, "this run works on " .. id .. " already")
	t.equal(#book(person).issues, 2)
end)

t.case("a run joins an issue there is with issue_open and its id", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	person:action("save", { text = "Honor Retry-After" })
	local id = book(person).issues[1].id
	local r1 = t.run({ id = "r1", store = store })
	local said = r1:tool("issue_open", { id = id })
	t.equal(said.line, "joined " .. id .. ": Honor Retry-After")
	local issue = listed(person, id)
	t.equal({ issue.column, issue.runs, issue.maker }, { "in_progress", { "r1" }, "person" }, "a Ready issue moves to In progress as a run joins it")
	t.equal(#book(person).issues, 1, "joining makes no issue")
	-- Another run joins it where it is.
	t.run({ id = "r2", store = store }):tool("issue_open", { id = id })
	t.equal(listed(person, id).runs, { "r1", "r2" })
	-- No run joins one that is not there, or one that is Done.
	t.errors(function()
		t.run({ id = "r3", store = store }):tool("issue_open", { id = "is-gone" })
	end, "there is no issue is-gone")
	r1:tool("issue_propose", { to = "done", reason = "fixed" })
	confirm(person, id)
	t.errors(function()
		t.run({ id = "r3", store = store }):tool("issue_open", { id = id })
	end, "is done")
	-- An issue needs its title.
	t.errors(function()
		t.run({ id = "r4", store = store }):tool("issue_open", {})
	end, "an issue needs its title")
	t.errors(function()
		t.run({ id = "r4", store = store }):tool("issue_open", { title = " \n " })
	end, "an issue needs its title")
end)

t.case("a run with no issue has no move of its own to propose", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	person:action("save", { text = "a" })
	local r1 = t.run({ id = "r1", store = store })
	t.errors(function()
		r1:tool("issue_propose", { to = "in_review", reason = "it is" })
	end, "this run works on no issue")
	-- Its end and its landing propose nothing.
	r1:run_end({ stop = "Stop", text = "Found it." })
	r1:landed({ run = "r1", repos = { "heiko-agent" } })
	t.equal(#book(person).moves, 0)
end)

t.case("a fork of a run with no issue has none, and one of a run with one has its", function()
	local store = {}
	local run = t.run({ id = "person", store = store })
	t.equal(run:started({ run = "fork", parent = "look", text = "Try backoff." }), nil)
	local id = open_in(run, "retry", "Honor Retry-After")
	t.equal(run:started({ run = "fork-2", parent = "retry", text = "Again." }), id)
	t.equal(listed(run, id).runs, { "retry", "fork-2" })
end)

t.case("a fork works on its parent's issue", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "main", "Honor Retry-After")
	t.equal(run:started({ run = "fork", parent = "main", issue = id, text = "Try backoff instead." }), id)
	t.equal(listed(run, id).runs, { "main", "fork" })
	-- Even one heiko named no issue for, or another.
	local other = open_in(run, "side", "Something else")
	t.equal(run:started({ run = "fork-2", parent = "main", text = "Again." }), id)
	t.equal(run:started({ run = "fork-3", parent = "main", issue = other, text = "Again." }), id)
	t.equal(listed(run, id).runs, { "main", "fork", "fork-2", "fork-3" })
	t.equal(#book(run).issues, 2)
end)

t.case("a run moves no issue: it proposes, and the person confirms", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	local id = open_in(person, "r1", "fix it")
	local run = t.run({ id = "r1", store = store, now = "2026-11-05T09:00:00Z" })
	-- With no id, the issue the run works on.
	local said = run:tool("issue_propose", { to = "in_review", reason = "The tests pass." })
	t.equal(said.line, "asked to move " .. id .. " to In review")
	t.equal(listed(run, id).column, "in_progress", "proposing moves nothing")
	local move = move_of(run, id)
	t.equal({ move.issue, move.run, move.to, move.title, move.line }, { id, "r1", "in_review", "The tests pass.", "Move " .. id .. " to In review?" })
	t.equal(move.confirm, { label = "Move to In review", action = "confirm", args = { move = move.id } })
	t.equal(move.refuse, { label = "Leave in In progress", action = "refuse", args = { move = move.id } })
	t.equal(run:tool("issue_show", {}).issue.proposed.to, "in_review")
	confirm(person, id)
	t.equal(listed(run, id).column, "in_review")
	t.equal(#book(run).moves, 0)
	-- Done takes its reason, which is kept with the issue.
	t.errors(function()
		run:tool("issue_propose", { to = "done" })
	end, "say why")
	run:tool("issue_propose", { to = "done", reason = "Landed and verified." })
	confirm(person, id)
	t.equal(listed(run, id).column, "done")
	t.equal(run:tool("issue_show", { id = id }).issue.close_reason, "Landed and verified.")
	t.equal(store["issue/" .. id].closed, person.data.now.unix)
end)

t.case("a run with no issue names the one it proposes for", function()
	local run = t.run({ id = "r1" })
	t.errors(function()
		run:tool("issue_propose", { to = "in_review" })
	end, "this run works on no issue")
	t.errors(function()
		run:tool("issue_propose", { id = "is-none", to = "in_review" })
	end, "there is no issue is-none")
end)

t.case("a refused move changes nothing, and the same run does not ask the same again", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	local id = open_in(person, "r1", "fix it")
	local run = t.run({ id = "r1", store = store })
	run:tool("issue_propose", { to = "in_review" })
	local before = book(person).issues
	refuse(person, id)
	t.equal(book(person).issues, before)
	t.equal(#book(person).moves, 0)
	local again = run:tool("issue_propose", { to = "in_review" })
	t.equal(again.move, nil)
	t.contains(again.line, "the person left " .. id .. " in In progress")
	t.equal(#book(person).moves, 0)
	-- Its end asks nothing either.
	run:run_end({ stop = "Stop", text = "Done." })
	t.equal(#book(person).moves, 0)
	-- Another move, or another run, may ask.
	t.equal(type(run:tool("issue_propose", { to = "done", reason = "it works" }).move), "string")
	refuse(person, id)
	t.equal(type(t.run({ id = "r9", store = store }):tool("issue_propose", { id = id, to = "in_review" }).move), "string")
	-- Once its column changed, what was declined is forgotten.
	confirm(person, id)
	t.equal(store["issue/" .. id].declined, nil)
end)

t.case("one move waits for an issue: a newer one takes its place", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "r1", "fix it")
	local first = run:tool("issue_propose", { to = "in_review" }).move
	local second = run:tool("issue_propose", { to = "done", reason = "nothing to land" }).move
	t.equal(first ~= second, true)
	t.equal(#book(run).moves, 1)
	t.equal(move_of(run, id).to, "done")
	-- The first, pressed late on another device, is gone: nothing moves.
	run:action("confirm", { move = first })
	t.equal(listed(run, id).column, "in_progress")
	t.equal(#book(run).moves, 1)
end)

t.case("a move to the column an issue is in is not made, and one that waits goes when the issue gets there", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "r1", "fix it")
	run:tool("issue_propose", { to = "in_review" })
	confirm(run, id)
	local said = run:tool("issue_propose", { to = "in_review" })
	t.equal(said.move, nil)
	t.contains(said.line, "is in In review already")
	t.equal(#book(run).moves, 0)
	-- An issue born waiting; a run asks that it wait no more; its blocker
	-- goes to Done first, so it shows Ready by itself.
	local blocker = run:tool("issue_create", { title = "first" }).issue.id
	local waits = run:tool("issue_create", { title = "second", blocked_by = { blocker } }).issue.id
	local asked = run:tool("issue_link", { id = waits, kind = "blocked_by", on = blocker, remove = true })
	t.equal(type(asked.move), "string")
	t.equal(move_of(run, waits).to, "ready")
	t.equal(move_of(run, waits).refuse.label, "Leave in Blocked")
	finish(run, blocker)
	t.equal(listed(run, waits).column, "ready")
	t.equal(move_of(run, waits), nil)
end)

t.case("a link that would make a Ready issue wait is proposed, and made when confirmed", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "blocker" }).issue.id
	local b = run:tool("issue_create", { title = "blocked" }).issue.id
	-- `a blocks b`: b would wait on a.
	local asked = run:tool("issue_link", { id = a, kind = "blocks", on = b })
	t.equal(type(asked.move), "string")
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, {}, "no link yet")
	t.equal(listed(run, b).column, "ready")
	local move = move_of(run, b)
	t.equal({ move.to, move.title, move.line }, { "blocked", "Waits on " .. a .. ": blocker", "Move " .. b .. " to Blocked?" })
	confirm(run, b)
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, { a })
	t.equal(run:tool("issue_show", { id = a }).issue.blocks, { b })
	t.equal(listed(run, b).column, "blocked")
	t.equal(listed(run, b).waits_on, { { id = a, title = "blocker" } })
	t.equal(listed(run, a).blocks, { { id = b, title = "blocked" } })
	-- Taking it away would move it back: proposed too.
	run:tool("issue_link", { id = b, kind = "blocked_by", on = a, remove = true })
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, { a }, "the link stays until confirmed")
	confirm(run, b)
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, {})
	t.equal(listed(run, b).column, "ready")
end)

t.case("a link that changes no shown column is made at once", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "a" }).issue.id
	local b = open_in(run, "r1", "b")
	-- b is In progress: a link to a blocker does not move it.
	local said = run:tool("issue_link", { id = b, kind = "blocked_by", on = a })
	t.equal(said.move, nil)
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, { a })
	t.equal(listed(run, b).column, "in_progress")
	run:tool("issue_link", { id = b, kind = "blocked_by", on = a, remove = true })
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, {})
	-- Nor does one to a blocker that is Done, or a link of another kind.
	finish(run, b)
	run:tool("issue_link", { id = a, kind = "blocked_by", on = b })
	run:tool("issue_link", { id = a, kind = "related", on = b })
	t.equal(listed(run, a).column, "ready")
	t.equal(#book(run).moves, 0)
end)

t.property("blocks and blocked_by always agree on direction and removal", function(draw)
	local run = t.run({ id = "r1" })
	local blocker = run:tool("issue_create", { title = "blocker" }).issue.id
	local blocked = run:tool("issue_create", { title = "blocked" }).issue.id
	local add_kind = draw(g.sampled_from({ "blocks", "blocked_by" }))
	local rem_kind = draw(g.sampled_from({ "blocks", "blocked_by" }))
	if add_kind == "blocks" then
		run:tool("issue_link", { id = blocker, kind = "blocks", on = blocked })
	else
		run:tool("issue_link", { id = blocked, kind = "blocked_by", on = blocker })
	end
	confirm(run, blocked)
	t.equal(run:tool("issue_show", { id = blocked }).issue.blocked_by, { blocker })
	t.equal(run:tool("issue_show", { id = blocker }).issue.blocks, { blocked })
	t.equal(ids(run:tool("issue_ready", {}).ready), { blocker })
	if rem_kind == "blocks" then
		run:tool("issue_link", { id = blocker, kind = "blocks", on = blocked, remove = true })
	else
		run:tool("issue_link", { id = blocked, kind = "blocked_by", on = blocker, remove = true })
	end
	confirm(run, blocked)
	t.equal(run:tool("issue_show", { id = blocked }).issue.blocked_by, {})
	t.equal(run:tool("issue_show", { id = blocker }).issue.blocks, {})
end, { cases = 20 })

t.case("refuses a blocks link that closes a cycle, naming it", function()
	local run = t.run({})
	local a = run:tool("issue_create", { title = "a" }).issue.id
	local b = run:tool("issue_create", { title = "b", blocked_by = { a } }).issue.id
	local c = run:tool("issue_create", { title = "c", blocked_by = { b } }).issue.id
	local why = t.errors(function()
		run:tool("issue_link", { id = c, kind = "blocks", on = a })
	end)
	t.contains(why, a .. " blocks " .. b .. " blocks " .. c)
	t.errors(function()
		run:tool("issue_propose", { id = a, to = "blocked", reason = c })
	end, "that closes a cycle")
	t.equal(#book(run).moves, 0)
end)

t.case("a cycle that closed while a move waited is refused as the person confirms", function()
	local run = t.run({ id = "r1" })
	local a = open_in(run, "ra", "a")
	local b = open_in(run, "rb", "b")
	-- Both In progress: a asks to wait on b, then b is made to wait on a.
	run:tool("issue_propose", { id = a, to = "blocked", reason = b })
	run:tool("issue_link", { id = b, kind = "blocked_by", on = a })
	local move = move_of(run, a)
	t.errors(function()
		run:action("confirm", { move = move.id })
	end, "that closes a cycle")
	t.equal(listed(run, a).column, "in_progress")
	t.equal(move_of(run, a).id, move.id, "the move still waits")
end)

t.case("blocked takes what an issue waits on: an issue, or what outside heiko", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "r1", "ship it")
	t.errors(function()
		run:tool("issue_propose", { to = "blocked" })
	end, "say what")
	run:tool("issue_propose", { to = "blocked", reason = "the vendor's answer" })
	t.equal(move_of(run, id).title, "Waits on the vendor's answer")
	confirm(run, id)
	t.equal({ listed(run, id).column, listed(run, id).blocked }, { "blocked", "the vendor's answer" })
	-- It leaves Blocked as it leaves any column, and the text goes.
	run:tool("issue_propose", { to = "in_review" })
	confirm(run, id)
	t.equal({ listed(run, id).column, listed(run, id).blocked }, { "in_review", nil })
	-- On an issue: it is linked, and Ready again once that one is Done.
	local other = run:tool("issue_create", { title = "the other" }).issue.id
	run:tool("issue_propose", { to = "blocked", reason = other })
	t.equal(move_of(run, id).title, "Waits on " .. other .. ": the other")
	confirm(run, id)
	t.equal(listed(run, id).column, "blocked")
	t.equal(listed(run, id).waits_on, { { id = other, title = "the other" } })
	finish(run, other)
	t.equal({ listed(run, id).column, listed(run, id).runs }, { "ready", { "r1" } })
	t.errors(function()
		run:tool("issue_propose", { to = "blocked", reason = other })
	end, "is done")
end)

t.case("a run that ended by itself proposes In review with its last words, and moves nothing", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	local id = open_in(person, "r1", "fix it")
	local run = t.run({ id = "r1", store = store })
	run:run_end({ stop = "Cancelled", text = "half way" })
	t.equal(#book(person).moves, 0, "a run that was stopped proposes nothing")
	run:run_end({ stop = "Stop", text = "The hint wins over our backoff now.\nTests pass." })
	local move = move_of(person, id)
	t.equal({ move.to, move.run, move.title, move.line }, { "in_review", "r1", "Ready for review", "The hint wins over our backoff now. Tests pass." })
	local issue = listed(person, id)
	t.equal({ issue.column, issue.runs }, { "in_progress", { "r1" } }, "the run stays its issue's")
	confirm(person, id)
	-- In In review already, its next end proposes nothing.
	run:run_end({ stop = "Stop", text = "Still done." })
	t.equal(#book(person).moves, 0)
	-- A run with no issue says nothing.
	t.run({ id = "stray", store = store }):run_end({ stop = "Stop", text = "bye" })
	t.equal(#book(person).moves, 0)
end)

t.case("a run's last words stay valid UTF-8 when cut", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "r1", "utf8 safe")
	run:run_end({ stop = "Stop", text = string.rep("é", 700) })
	local line = move_of(run, id).line
	t.equal(utf8.len(line), 120)
end)

t.case("a landed run proposes Done, naming where it landed", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "r2", "Spread out rotations")
	run:landed({ run = "r2", repos = { "heiko-agent", "heiko-plugins" } })
	local move = move_of(run, id)
	t.equal({ move.to, move.run, move.title, move.line }, { "done", "r2", "Landed in heiko-agent and heiko-plugins", "Landed. Move " .. id .. " to Done?" })
	t.equal(move.confirm.label, "Move to Done")
	t.equal(move.refuse.label, "Leave in In progress")
	-- Refused, another landing asks again: it is news.
	refuse(run, id)
	run:landed({ run = "r2", repos = { "a", "b", "c" } })
	t.equal(move_of(run, id).title, "Landed in a, b and c")
	run:landed({ run = "r2", repos = { "a" } })
	t.equal(move_of(run, id).title, "Landed in a")
	confirm(run, id)
	t.equal(listed(run, id).column, "done")
	t.equal(run:tool("issue_show", { id = id }).issue.close_reason, "Landed in a")
	-- Done already, or no issue's: nothing to propose.
	run:landed({ run = "r2", repos = { "a" } })
	run:landed({ run = "stray", repos = { "a" } })
	t.equal(#book(run).moves, 0)
end)

t.case("a tool given bad arguments changes nothing", function()
	local run = t.run({})
	local id = run:tool("issue_create", { title = "a" }).issue.id
	local before = t.run({ store = run.store }):tool("issue_show", { id = id }).issue
	t.errors(function()
		run:tool("issue_update", { id = id, title = "b", priority = "P9" })
	end)
	t.equal(run:tool("issue_show", { id = id }).issue, before)
	t.errors(function()
		run:tool("issue_create", { title = "c", blocked_by = { "is-none" } })
	end, "there is no issue is-none")
	t.equal(#book(run).issues, 1)
end)

t.case("an epic goes to Done once its children have, and counts them", function()
	local run = t.run({})
	local epic = run:tool("issue_create", { title = "the board", type = "epic" }).issue.id
	local child = run:tool("issue_create", { title = "columns", parent = epic }).issue.id
	t.equal(child, epic .. ".1")
	t.equal(run:tool("issue_create", { title = "drag", parent = epic }).issue.id, epic .. ".2")
	t.errors(function()
		run:tool("issue_propose", { id = epic, to = "done", reason = "done" })
	end, "2 of its 2 children not done")
	finish(run, child)
	finish(run, epic .. ".2")
	t.equal(run:tool("issue_show", { id = epic }).issue.progress, "2/2")
	run:tool("issue_propose", { id = epic, to = "done", reason = "done" })
	-- A child filed while the move waited: the person's confirm is refused.
	run:tool("issue_create", { title = "one more", parent = epic })
	t.errors(function()
		confirm(run, epic)
	end, "1 of its 3 children not done")
	t.equal(listed(run, epic).column, "ready")
	-- A landing proposes nothing for it either.
	run:started({ run = "r7", issue = epic, text = "Work on the board." })
	local before = move_of(run, epic)
	run:landed({ run = "r7", repos = { "a" } })
	t.equal(move_of(run, epic), before)
end)

t.case("an issue filed by a run is found while the run's issue", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "r1", "fix it")
	local found = run:tool("issue_create", { title = "refactor the store" }).issue.id
	t.equal(run:tool("issue_show", { id = found }).issue.links, { { kind = "found_while", id = id } })
	-- A run with no issue files one found while nothing.
	local stray = t.run({ id = "stray", store = run.store }):tool("issue_create", { title = "a stray find" }).issue.id
	t.equal(run:tool("issue_show", { id = stray }).issue.links, {})
end)

t.case("issue_list filters by the column an issue shows in, and by run", function()
	local run = t.run({ id = "r1" })
	local a = open_in(run, "r1", "a")
	local b = run:tool("issue_create", { title = "b" }).issue.id
	local c = run:tool("issue_create", { title = "c", blocked_by = { b } }).issue.id
	t.equal(ids(run:tool("issue_list", { column = "in_progress" }).issues), { a })
	t.equal(ids(run:tool("issue_list", { column = "ready" }).issues), { b })
	t.equal(ids(run:tool("issue_list", { column = "blocked" }).issues), { c })
	t.equal(ids(run:tool("issue_list", { run = "r1" }).issues), { a })
	t.equal(run:tool("issue_list", { run = "r1" }).issues[1].runs, { "r1" })
	t.equal(#run:tool("issue_list", { run = "r2" }).issues, 0)
	t.equal(#run:tool("issue_list", {}).issues, 3)
end)

t.case("the tools that moved issues are gone", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "a" }).issue.id
	for _, name in ipairs({ "issue_claim", "issue_close", "issue_defer" }) do
		t.errors(function()
			run:tool(name, { id = id })
		end, "no tool " .. name)
	end
	for _, name in ipairs({ "move", "ask", "cancel", "close", "block", "reopen", "defer", "let_go", "check", "comment" }) do
		t.errors(function()
			run:action(name, { id = id, card = id, to = "done" })
		end)
	end
	t.equal(listed(run, id).column, "ready")
end)

t.case("dispatch asks the person, and once allowed starts a run on the issue", function()
	local run = t.run({
		id = "r1",
		allow = { allowed = true, reason = "" },
		chats = {
			start = function(chat)
				return { run = "r-new", repo = chat.repo }
			end,
		},
	})
	run:action("save", { text = "fix it" })
	local id = book(run).issues[1].id
	local said = run:tool("issue_dispatch", { id = id })
	t.equal(#run.allows, 1)
	t.equal(run.allows[1].title, "Start a run on " .. id)
	t.equal(#run.chats, 1)
	t.equal({ run.chats[1].kind, run.chats[1].issue }, { "start", id })
	t.starts_with(run.chats[1].text, "Work on " .. id .. ": fix it.")
	t.contains(said, "r-new")
	-- Asking for the run moves nothing and joins nothing: heiko tells of
	-- the run, and that does.
	t.equal({ listed(run, id).column, listed(run, id).runs }, { "ready", {} })
	t.equal(run.store["starting/" .. id], nil)
	run:started({ run = "r-new", issue = id, text = run.chats[1].text })
	t.equal({ listed(run, id).column, listed(run, id).runs }, { "in_progress", { "r-new" } })
end)

t.case("dispatch starts only a ready issue, and nothing the person did not allow", function()
	local run = t.run({ id = "r1", allow = { allowed = false, reason = "not now" } })
	run:action("save", { text = "fix it" })
	local id = book(run).issues[1].id
	t.equal(run:tool("issue_dispatch", { id = id }), "The person did not allow it: not now")
	t.equal(#run.chats, 0)
	local going = open_in(run, "r1", "busy")
	t.errors(function()
		run:tool("issue_dispatch", { id = going })
	end, "only a ready issue is started")
	t.equal(#run.allows, 1)
end)

t.case("a dispatch for an issue started meanwhile starts nothing", function()
	local shared = {}
	local id
	local run = t.run({
		id = "r1",
		store = shared,
		allow = function()
			-- The person starts a run on it while they are asked.
			t.run({ id = "person", store = shared }):started({ run = "r2", issue = id, text = "Go." })
			return { allowed = true, reason = "" }
		end,
	})
	run:action("save", { text = "fix it" })
	id = book(run).issues[1].id
	local said = run:tool("issue_dispatch", { id = id })
	t.contains(said, "is in In progress now: nothing was started")
	t.equal(#run.chats, 0)
	t.equal(listed(run, id).runs, { "r2" })
end)

-- Regression: the start is reserved BEFORE `cmd.chats.start` is asked,
-- so a second press starts nothing, and a `rev` that moves meanwhile
-- never asks for a second run. The reservation is no run of the issue.
t.case("a start is reserved first, asks for one run, and shows as no run", function()
	local store = {}
	local starts = 0
	local seen, second
	local id
	local run = t.run({
		id = "r1",
		store = store,
		chats = {
			start = function(chat)
				starts += 1
				seen = { reserved = store["starting/" .. id] ~= nil, issue = chat.issue }
				local other = t.run({ id = "phone", store = store })
				second = other:action("start", { issue = id })
				t.equal(#other.chats, 0, "the second press asks for no run")
				t.equal(listed(other, id).runs, {}, "a start under way is no run")
				t.equal(listed(other, id).column, "ready")
				-- Another run changes the store while the run starts.
				store.rev = (store.rev or 0) + 10
				return { run = "chat-99" }
			end,
		},
	})
	run:action("save", { text = "build it" })
	id = book(run).issues[1].id
	local said = run:action("start", { issue = id })
	t.equal(starts, 1, "cmd.chats.start runs once")
	t.equal(seen, { reserved = true, issue = id })
	t.contains(second, "is being started in a run already")
	t.contains(said, "chat-99")
	t.equal(store["starting/" .. id], nil, "the reservation ends with the start")
end)

t.case("a start that fails says so and reserves nothing; a Done issue is not started", function()
	local run = t.run({
		id = "r1",
		chats = {
			start = function()
				error("no model is signed in", 0)
			end,
		},
	})
	run:action("save", { text = "build it" })
	local id = book(run).issues[1].id
	t.contains(run:action("start", { issue = id }), "was not started: no model is signed in")
	t.equal(run.store["starting/" .. id], nil)
	finish(run, id)
	t.contains(run:action("start", { issue = id }), "is done: nothing was started")
	t.equal(#run.chats, 1)
end)

-- Regression: issue_dispatch asks the person once even if `rev` moves
-- while they decide.
t.case("issue_dispatch never asks the person twice when rev moves", function()
	local store = {}
	local allows, starts = 0, 0
	local run = t.run({
		id = "r1",
		store = store,
		allow = function()
			allows += 1
			store.rev = (store.rev or 0) + 5
			return { allowed = true }
		end,
		chats = {
			start = function()
				starts += 1
				return { run = "chat-2" }
			end,
		},
	})
	run:action("save", { text = "hand off" })
	local id = book(run).issues[1].id
	run:tool("issue_dispatch", { id = id })
	t.equal(allows, 1, "cmd.allow must not repeat")
	t.equal(starts, 1, "cmd.chats.start must not repeat")
end)

t.case("issue_create auto-starts a run for an unblocked issue and reports the started run", function()
	local run = t.run({
		id = "r1",
		chats = {
			start = function(chat)
				return { run = "auto-1", repo = chat.repo }
			end,
		},
	})
	local res = run:tool("issue_create", {
		title = "Fix retry jitter",
		description = "Spread retries over the backoff window.",
		criteria = { "Jitter is bounded" },
	})
	local id = res.issue.id
	t.equal(res.run, "auto-1")
	t.contains(res.line, "auto-1")
	t.contains(res.auto_start, "auto-1")
	t.equal(#run.chats, 1)
	t.equal({ run.chats[1].kind, run.chats[1].issue }, { "start", id })
	t.starts_with(run.chats[1].text, "Work on " .. id .. ": Fix retry jitter.")
	t.contains(run.chats[1].text, "Jitter is bounded")
	t.equal(run.store["starting/" .. id], nil, "reservation is released after auto-start")
	-- Once heiko notifies run_started, the issue moves to In progress with the run.
	run:started({ run = "auto-1", issue = id, text = run.chats[1].text })
	t.equal({ listed(run, id).column, listed(run, id).runs }, { "in_progress", { "auto-1" } })
end)

t.case("issue_create does not auto-start a blocked issue", function()
	local run = t.run({ id = "r1" })
	run:action("save", { text = "Prerequisite work" })
	local blocker = book(run).issues[1].id
	local res = run:tool("issue_create", {
		title = "Follow-up work",
		blocked_by = { blocker },
	})
	t.equal(res.issue.column, "blocked")
	t.equal(res.run, nil)
	t.contains(res.auto_start, "blocked")
	t.contains(res.line, "blocked")
	t.equal(#run.chats, 0, "blocked issues must not auto-start a run")
end)

t.case("issue_create caps auto-start recursion depth across agent-filed chains", function()
	local store = {}
	-- Depth 0: user conversation working on an issue opened via issue_open.
	local r0 = t.run({
		id = "r0",
		store = store,
		chats = {
			start = function()
				return { run = "r1" }
			end,
		},
	})
	r0:tool("issue_open", { title = "Root work" })
	local first = r0:tool("issue_create", { title = "Depth 1 follow-up" })
	t.equal(first.run, "r1", "depth 0 -> depth 1 auto-starts")
	t.equal(#r0.chats, 1)
	r0:started({ run = "r1", issue = first.issue.id, text = r0.chats[1].text })

	-- Depth 1: auto-started run r1 files a follow-up (depth 1 < 2, still allowed).
	local r1 = t.run({
		id = "r1",
		store = store,
		chats = {
			start = function()
				return { run = "r2" }
			end,
		},
	})
	local second = r1:tool("issue_create", { title = "Depth 2 follow-up" })
	t.equal(second.run, "r2", "depth 1 -> depth 2 auto-starts")
	t.equal(#r1.chats, 1)
	r1:started({ run = "r2", issue = second.issue.id, text = r1.chats[1].text })

	-- Depth 2: auto-started run r2 files another follow-up -> blocked by depth cap!
	local r2 = t.run({
		id = "r2",
		store = store,
		chats = {
			start = function()
				return { run = "r3" }
			end,
		},
	})
	local third = r2:tool("issue_create", { title = "Depth 3 follow-up" })
	t.equal(third.run, nil, "depth 2 -> depth 3 must not auto-start")
	t.equal(#r2.chats, 0, "no chat started when depth cap is reached")
	t.contains(third.auto_start, "depth cap")
	t.contains(third.line, "depth cap")
	-- The issue itself is still created in Ready.
	t.equal(listed(r2, third.issue.id).column, "ready")
end)

t.case("issue_create still succeeds and reports clearly if chats.start fails", function()
	local run = t.run({
		id = "r1",
		chats = {
			start = function()
				error("no model is signed in", 0)
			end,
		},
	})
	local res = run:tool("issue_create", { title = "Still filed" })
	t.equal(res.run, nil)
	t.contains(res.auto_start, "was not started: no model is signed in")
	t.equal(listed(run, res.issue.id).column, "ready")
	t.equal(run.store["starting/" .. res.issue.id], nil)
end)

t.case("as heiko starts, a start left under way is dropped, and nothing else moves", function()
	local run = t.run({ id = "r1" })
	local id = open_in(run, "dead", "cut off")
	run.store["starting/" .. id] = 1
	local before = book(run)
	run:recover({ runs = { "dead" } })
	t.equal(run.store["starting/" .. id], nil)
	t.equal(book(run), before, "a run cut off is still its issue's")
	t.equal(listed(run, id).runs, { "dead" })
end)

t.case("the band shows the issue the run works on; the row its id", function()
	local store = {}
	local person = t.run({ id = "person", store = store })
	person:action("save", { text = "fix it" })
	local id = book(person).issues[1].id
	person:tool("issue_update", { id = id, criteria = { "it works", "it is fast" } })
	local run = t.run({ id = "r1", store = store })
	t.equal(run:view().band, nil, "no issue, no band")
	person:started({ run = "r1", issue = id, text = "Work on it." })
	-- What a run is told is the same with an issue as with none: its
	-- prompt does not change between its turns.
	t.equal(run:start({ input = "work" }).instructions, t.run({}):start({ input = "work" }).instructions)
	t.equal(run:tool("issue_show", {}).issue.id, id, "the run reads its issue with no id")
	run:tool("issue_check", { id = id, criterion = 1 })
	local found = run:tool("issue_create", { title = "found on the way" }).issue.id
	local view = run:view()
	t.equal({ view.band.lead[1].text, view.band.lead[2].text, view.band.lead[3].text }, { id, "fix it", "1/2" })
	t.equal(view.row.line, id)
	local texts = t.ui.texts(view.band)
	t.equal(table.find(texts, "found: " .. found) ~= nil, true, json.encode(texts))
	t.equal(table.find(texts, "next ready: " .. found) ~= nil, true, json.encode(texts))
	-- Its end keeps the band: the run is still the issue's.
	run:run_end({ stop = "Stop", text = "done" })
	t.equal(run:view().row.line, id)
end)

t.case("the plugin's page draws the graph and the beads export, the graph first", function()
	local run = t.run({})
	local epic = run:tool("issue_create", { title = "the board", type = "epic" }).issue.id
	run:tool("issue_create", { title = "columns", parent = epic })
	local page = run:page("board", {})
	t.equal(#t.ui.find(page, "title"), 0, "the top bar already names Issues")
	t.equal(#t.ui.find(page, "graph"), 1, "the graph is the view it opens on")
	t.equal(#t.ui.find(run:page("board", { view = "board" }), "graph"), 1, "a view it no longer draws is the graph")
	t.equal(#t.ui.find(page, "board"), 0, "heiko draws the board")
	local exported = run:page("board", { view = "beads" })
	t.equal(string.find(json.encode(exported), "issue_type", 1, true) ~= nil, true)
	local other = t.run({})
	t.equal(other:action("import", { text = beads_text(run) }), "Imported 2 issues.")
	t.equal(book(other).issues, book(run).issues)
end)

t.case("the book names its columns, filters and views, and how to save", function()
	local run = t.run({})
	local b = book(run)
	t.equal(b.columns, {
		{ id = "ready", title = "Ready" },
		{ id = "in_progress", title = "In progress" },
		{ id = "in_review", title = "In review" },
		{ id = "blocked", title = "Blocked" },
		{ id = "done", title = "Done" },
	})
	t.equal(b.filters, { { id = "p0", label = "P0" }, { id = "bugs", label = "Bugs" }, { id = "done", label = "All done" } })
	t.equal(b.views, {
		{ label = "Graph", page = "board", params = { view = "graph" } },
		{ label = "Beads", page = "board", params = { view = "beads" } },
	})
	t.equal({ b.save, b.link_github, b.issues, b.moves }, { "save", "link_github", {}, {} })
	local data = run:project_data()
	t.equal(data.nav, { detail = "0" })
end)

t.case("an issue's tags say which filters it passes; one Done before today shows only by All done", function()
	local run = t.run({ id = "r1", now = "2026-11-05T23:00:00Z" })
	local bug = run:tool("issue_create", { title = "a bug", type = "bug", priority = "P0" }).issue.id
	local task = run:tool("issue_create", { title = "a task" }).issue.id
	t.equal(listed(run, bug).tags, { "p0", "bugs", "done" })
	t.equal(listed(run, task).tags, { "done" })
	finish(run, task)
	t.equal(listed(run, task).shown_by, nil, "closed today, it shows")
	run:at("2026-11-06T00:00:01Z")
	t.equal(listed(run, task).shown_by, "done")
	t.equal(listed(run, bug).shown_by, nil)
end)

t.case("the start prompt teaches the tools there are", function()
	local prompt = t.run({}):start({ input = "work" }).instructions
	for _, name in ipairs({ "issue_ready", "issue_create", "issue_check", "issue_propose", "issue_dispatch" }) do
		t.contains(prompt, name)
	end
	for _, gone in ipairs({ "issue_claim", "issue_close", "issue_defer", "claim" }) do
		t.equal(string.find(prompt, gone, 1, true), nil, gone)
	end
end)

-- An undo puts back what the run changed of an issue's fields, and
-- never where the issue is or who works on it: those are the person's.
t.case("undo puts back fields only: never the column or the runs", function()
	local store = {}
	local run = t.run({ id = "r1", store = store })
	local id = run:tool("issue_create", { title = "fix the sync", priority = "P2" }).issue.id
	local undo = run:tool("issue_update", { id = id, title = "fix it all", priority = "P0" }).undo
	t.equal({ undo.restore.column, undo.restore.runs, undo.restore.maker }, { nil, nil, nil })
	-- Meanwhile a run starts on it.
	run:started({ run = "r2", issue = id, text = "Go." })
	run:action("undo", undo)
	local issue = listed(run, id)
	t.equal({ issue.title, issue.priority }, { "fix the sync", "P2" })
	t.equal({ issue.column, issue.runs, issue.maker }, { "in_progress", { "r2" }, "agent" })
	-- A criterion checked is unchecked.
	run:tool("issue_update", { id = id, criteria = { "it works" } })
	local check = run:tool("issue_check", { id = id, criterion = 1 }).undo
	run:action("undo", check)
	t.equal(run:tool("issue_show", { id = id }).issue.criteria, { { n = 1, text = "it works", done = false } })
	-- An issue that has runs is not forgotten: its runs would have none.
	t.errors(function()
		run:action("undo", { forget = id })
	end, "has runs")
	t.equal(listed(run, id).runs, { "r2" })
end)

t.case("forgetting an issue takes its links and its move with it", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "a" }).issue.id
	local b = run:tool("issue_create", { title = "b", blocked_by = { a } }).issue.id
	local c = run:tool("issue_create", { title = "c" }).issue.id
	run:tool("issue_propose", { id = a, to = "in_review" })
	run:tool("issue_link", { id = c, kind = "blocked_by", on = a })
	t.equal(#book(run).moves, 2)
	run:action("undo", { forget = a })
	t.equal(#book(run).moves, 0, "its move, and the move that waited on it")
	t.equal(listed(run, b).column, "ready")
	local left = ids(book(run).issues)
	table.sort(left)
	local want = { b, c }
	table.sort(want)
	t.equal(left, want)
end)

t.case("create and update take json.null for what is not given", function()
	local run = t.run({ id = "r1" })
	local created = run:tool("issue_create", {
		title = "null safe",
		description = json.null,
		priority = json.null,
		parent = json.null,
		blocked_by = json.null,
	}).issue
	t.equal({ created.priority, created.column }, { "P2", "ready" })
	run:tool("issue_update", { id = created.id, title = json.null, priority = "P1" })
	t.equal(listed(run, created.id).title, "null safe")
end)

-- What a text makes of an issue, for any text: a title that says
-- something, on one line, never longer than it may be; nothing lost.
local texts = g.one_of({
	g.text({ min = 0, max = 200 }),
	g.lists(g.one_of({ g.text({ min = 0, max = 120 }), g.sampled_from({ "", " ", "\t", "é", "日本語のタイトル", "\r" }) }), { max = 5 }):map(function(rows)
		return table.concat(rows, "\n")
	end),
})

t.property("any text gives a title that is never empty and never long", function(draw)
	local text = draw(texts)
	local title, description = issues.split(text)
	-- The first line that says something, the plain way.
	local first
	for _, row in ipairs(heiko.text.lines(text)) do
		if not heiko.text.blank(row) then
			first = heiko.text.one_line(row)
			break
		end
	end
	t.equal(first == nil, heiko.text.blank(text), "a text says something when a line of it does")
	if first == nil then
		t.equal(title, nil, "a text that says nothing has no title")
	else
		t.equal(type(title), "string")
		t.equal(title ~= "", true, "a title says something")
		t.equal(utf8.len(title) ~= nil and utf8.len(title) <= issues.TITLE, true, "a title is short: " .. title)
		t.equal(heiko.text.one_line(title), title, "a title is one line")
		t.equal(utf8.len(description) ~= nil, true, "a description is text")
		-- Nothing is lost: what the title left out is in the description.
		if utf8.len(first) > issues.TITLE then
			t.ends_with(title, "…")
			t.starts_with(first, string.sub(title, 1, #title - #"…"))
			t.equal(description, heiko.text.trim(text), "a cut title keeps the whole text")
		else
			t.equal(title, first)
			t.equal(heiko.text.one_line(title .. " " .. description), heiko.text.one_line(text), "the title and the rest are the text")
		end
	end
	-- Saved, the same title; asked of a run, never an issue: a run
	-- starts on none.
	local run = t.run({ id = "r1" })
	local saved = pcall(function()
		run:action("save", { text = text })
	end)
	t.equal(saved, title ~= nil, "a text is saved exactly when it says something")
	if title ~= nil then
		t.equal(book(run).issues[1].title, title)
	end
	local before = #book(run).issues
	t.equal(run:started({ run = "r2", text = text }), nil)
	t.equal(#book(run).issues, before)
end, { cases = 200 })

-- A small world of issues, runs and moves, by drawn steps.
local function scripted(draw, store)
	local run = t.run({ id = "r1", store = store, now = "2026-11-05T09:00:00Z" })
	local made = {}
	for n = 1, draw(g.integers({ min = 1, max = 8 })) do
		local what = draw(g.sampled_from({ "save", "create", "start", "open", "start_on", "propose", "confirm", "land", "link" }))
		local id = #made > 0 and made[draw(g.integers({ min = 1, max = #made }))] or nil
		pcall(function()
			if what == "save" then
				run:action("save", { text = "saved " .. n })
			elseif what == "create" then
				table.insert(made, run:tool("issue_create", { title = "filed " .. n, blocked_by = id and { id } or nil }).issue.id)
			elseif what == "start" then
				run:started({ run = "run-" .. n, text = "asked " .. n })
			elseif what == "open" then
				table.insert(made, open_in(run, "run-" .. draw(g.integers({ min = 1, max = n })), "opened " .. n))
			elseif what == "start_on" and id then
				run:started({ run = "run-" .. n, issue = id, text = "go" })
			elseif what == "propose" and id then
				run:tool("issue_propose", { id = id, to = draw(g.sampled_from({ "in_review", "done", "blocked" })), reason = "because" })
			elseif what == "confirm" then
				local moves = book(run).moves
				if #moves > 0 then
					run:action("confirm", moves[1].confirm.args)
				end
			elseif what == "land" then
				run:landed({ run = "run-" .. draw(g.integers({ min = 1, max = n })), repos = { "a" } })
			elseif what == "link" and id then
				run:tool("issue_link", { id = id, kind = "blocked_by", on = made[1] })
			end
		end)
	end
	return run
end

-- What a restart, another run or another device reads of the same
-- store is the same book: nothing of it lives in a run.
t.property("the book is the same from any run on the project's store", function(draw)
	local store = {}
	local run = scripted(draw, store)
	local data = run:project_data()
	local other = t.run({ id = "another", store = store, now = "2026-11-05T09:00:00Z" })
	t.equal(other:project_data(), data, "from another run")
	local copy = json.decode(json.encode({ store = store })).store
	local restarted = t.run({ id = "restarted", store = copy, now = "2026-11-05T09:00:00Z" })
	restarted:recover({ runs = {} })
	t.equal(restarted:project_data(), data, "from the store read back")
	-- And the beads export carries it whole to another project.
	local imported = t.run({ id = "elsewhere", now = "2026-11-05T09:00:00Z" })
	imported:action("import", { text = beads_text(run) })
	t.equal(book(imported).issues, data.issues.issues, "from the export")
end, { cases = 100 })

-- The book of a small scripted world, for heiko's own tests to read
-- (`fixtures/book.json`): every column, both makers, a fork, an issue
-- that waits on another and one on something else, a move that waits,
-- an issue Done before today, and a run that only investigated, on no
-- issue. Every other issue a run's agent opened as it turned to code.
t.fixture("book", function()
	local store = {}
	local run = t.run({ id = "main", project = "heiko-agent", store = store, now = "2026-11-04T16:00:00Z" })
	-- The run `id`'s agent opens its issue, at the run's time.
	local function opened(id, title, description)
		local at = run.data.now.iso
		return t.run({ id = id, project = "heiko-agent", store = store, now = at }):tool("issue_open", { title = title, description = description }).issue.id
	end
	run:action("save", { text = "Retry budget per request\n\nCount retries per request, not per connection." })
	run:started({ run = "old", text = "Bump the pinned toolchain" })
	local old = opened("old", "Bump the pinned toolchain")
	run:tool("issue_propose", { id = old, to = "done", reason = "Bumped, and the build is green." })
	run:action("confirm", book(run).moves[1].confirm.args)
	run:at("2026-11-05T09:00:00Z")
	run:started({ run = "retry", text = "Servers send Retry-After on 429 and 503, and the loop ignores it." })
	local honor = opened("retry", "Honor Retry-After on 429 and 503", "The hint should win over our own backoff.")
	run:started({ run = "fork", parent = "retry", issue = honor, text = "Try exponential backoff instead." })
	run:at("2026-11-05T09:10:00Z")
	local log = run:tool("issue_create", { title = "Log malformed headers once per run", priority = "P3", type = "bug" }).issue.id
	run:tool("issue_create", { title = "Document the header's log line", priority = "P1", blocked_by = { log } })
	run:at("2026-11-05T09:20:00Z")
	local jitter = opened("jitter", "Spread out connection rotations with jitter")
	local vendor = opened("vendor", "Ask the vendor for a higher rate limit")
	-- It only reads: it has no issue, and the book does not list it.
	t.equal(run:started({ run = "audit", text = "Hey, I want you to do an audit of the last 24h of changes." }), nil)
	local jitter_run = t.run({ id = "jitter", project = "heiko-agent", store = store, now = "2026-11-05T09:30:00Z" })
	jitter_run:tool("issue_propose", { to = "in_review", reason = "Rotations are spread over the window." })
	jitter_run:action("confirm", book(jitter_run).moves[1].confirm.args)
	local vendor_run = t.run({ id = "vendor", project = "heiko-agent", store = store, now = "2026-11-05T09:40:00Z" })
	vendor_run:tool("issue_propose", { to = "blocked", reason = "the vendor's answer" })
	vendor_run:action("confirm", book(vendor_run).moves[1].confirm.args)
	run:at("2026-11-05T09:50:00Z")
	run:landed({ run = "jitter", repos = { "heiko-agent", "heiko-plugins" } })
	t.equal({ jitter ~= nil, vendor ~= nil }, { true, true })
	return book(run)
end)

t.case("tracks multi-repo PR lifecycles and linked GitHub issues across shipped, updated, and merged stages", function()
	local store = {}
	local person = t.run({ id = "person", store = store, now = "2026-11-05T10:00:00Z" })
	local run = t.run({ id = "r1", store = store, now = "2026-11-05T10:05:00Z" })
	local id = run:tool("issue_open", { title = "Ship multi-repo auth" }).issue.id
	run:tool("issue_update", { id = id, criteria = { "API passes", "UI passes" } })

	-- Link GitHub issues via both tool and UI action (`owner/repo#N` and URL).
	local linked = run:tool("issue_link_github", {
		repo = "acme/api",
		number = 12,
		title = "Token refresh race",
	})
	t.equal(linked.line, id .. ": linked acme/api#12")
	person:action("link_github", {
		issue = id,
		ref = "https://github.com/acme/web/issues/77",
		title = "Show expired session banner",
	})
	t.equal(listed(person, id).github_issues, {
		{
			repo = "acme/api",
			number = 12,
			title = "Token refresh race",
			url = "https://github.com/acme/api/issues/12",
		},
		{
			repo = "acme/web",
			number = 77,
			title = "Show expired session banner",
			url = "https://github.com/acme/web/issues/77",
		},
	})

	-- Run ends, proposing In review; shipping PRs moves directly to In review
	-- and settles the waiting move.
	run:run_end({ stop = "Stop", text = "Ready for PRs." })
	t.equal(#book(person).moves, 1)
	person:landed({
		run = "r1",
		repos = { "api", "web" },
		stage = "shipped",
		prs = {
			{
				repo = "acme/api",
				number = 101,
				url = "https://github.com/acme/api/pull/101",
				state = "open",
				checks = "running",
				review = "pending",
			},
			{
				repo = "acme/web",
				number = 202,
				url = "https://github.com/acme/web/pull/202",
				state = "open",
				checks = "running",
				review = "none",
			},
		},
	})
	t.equal(listed(person, id).column, "in_review")
	t.equal(#book(person).moves, 0)
	t.equal(#listed(person, id).prs, 2)

	-- Polling updates checks & review on one PR without losing the other.
	person:landed({
		run = "r1",
		repos = { "api" },
		stage = "updated",
		prs = {
			{
				repo = "acme/api",
				number = 101,
				state = "open",
				checks = "passed",
				review = "approved",
			},
		},
	})
	t.equal(listed(person, id).prs[1].checks, "passed")
	t.equal(listed(person, id).prs[1].review, "approved")
	t.equal(listed(person, id).prs[2].number, 202)

	-- Merging while criteria remain unchecked proposes Done instead of forcing it.
	run:tool("issue_check", { id = id, criterion = 1 })
	person:landed({
		run = "r1",
		repos = { "api", "web" },
		stage = "merged",
	})
	t.equal(listed(person, id).column, "in_review")
	t.equal(listed(person, id).prs[1].state, "merged")
	t.equal(listed(person, id).prs[2].state, "merged")
	t.equal(move_of(person, id).title, "Merged in api and web")

	-- With all criteria checked, merging moves directly to Done!
	local r2 = t.run({ id = "r2", store = store, now = "2026-11-05T10:20:00Z" })
	local id2 = r2:tool("issue_open", { title = "Hotfix header" }).issue.id
	person:landed({
		run = "r2",
		repos = { "api" },
		stage = "shipped",
		prs = { { repo = "acme/api", number = 105, state = "open" } },
	})
	person:landed({
		run = "r2",
		repos = { "api" },
		stage = "merged",
	})
	t.equal(listed(person, id2).column, "done")
	t.equal(r2:tool("issue_show", {}).issue.close_reason, "Merged in api")

	-- Unlinking removes the GitHub issue cleanly.
	run:tool("issue_link_github", { repo = "acme/api", number = 12, remove = true })
	t.equal(#listed(person, id).github_issues, 1)
end)

t.property("run_landed PR upserts never duplicate (repo, number), preserve siblings, and gate Done on criteria", function(draw)
	local store = {}
	local person = t.run({ id = "person", store = store, now = "2026-11-05T10:00:00Z" })
	local run = t.run({ id = "r1", store = store, now = "2026-11-05T10:05:00Z" })
	local id = run:tool("issue_open", { title = "Multi-repo PR property" }).issue.id
	local total_criteria = draw(g.integers({ min = 0, max = 2 }))
	local checked_count = draw(g.integers({ min = 0, max = total_criteria }))
	if total_criteria > 0 then
		local criteria = {}
		for i = 1, total_criteria do
			table.insert(criteria, "Criterion " .. tostring(i))
		end
		run:tool("issue_update", { id = id, criteria = criteria })
		for i = 1, checked_count do
			run:tool("issue_check", { id = id, criterion = i })
		end
	end
	local all_met = checked_count == total_criteria

	local pool = {
		{ repo = "acme/api", number = 10 },
		{ repo = "acme/web", number = 20 },
		{ repo = "acme/cli", number = 30 },
	}
	local expected_keys = {}
	local reached_done = false
	local steps = draw(g.integers({ min = 1, max = 8 }))
	for _ = 1, steps do
		local stage = draw(g.sampled_from({ "shipped", "updated", "merged" }))
		local count = draw(g.integers({ min = 1, max = #pool }))
		local batch = {}
		for _ = 1, count do
			local pick = pool[draw(g.integers({ min = 1, max = #pool }))]
			local state = stage == "merged" and "merged" or draw(g.sampled_from({ "open", "draft" }))
			local checks = draw(g.sampled_from({ "none", "running", "passed", "failed" }))
			local review = draw(g.sampled_from({ "none", "pending", "approved", "changes_requested" }))
			table.insert(batch, {
				repo = pick.repo,
				number = pick.number,
				url = "https://github.com/" .. pick.repo .. "/pull/" .. tostring(pick.number),
				state = state,
				checks = checks,
				review = review,
			})
			expected_keys[pick.repo .. "#" .. tostring(pick.number)] = true
		end
		person:landed({
			run = "r1",
			repos = { "api", "web" },
			stage = stage,
			prs = batch,
		})
		local head = listed(person, id)
		-- No duplicate (repo, number) entries, and every previously seen PR stays tracked.
		local seen = {}
		for _, pr in ipairs(head.prs or {}) do
			local key = pr.repo .. "#" .. tostring(pr.number)
			t.equal(seen[key], nil, "duplicate PR " .. key)
			seen[key] = pr
		end
		for key in pairs(expected_keys) do
			t.equal(seen[key] ~= nil, true, "lost previously tracked PR " .. key)
		end
		if stage == "merged" and all_met then
			reached_done = true
		end
		if reached_done then
			t.equal(head.column, "done", "once done, later shipped/updated events must not regress column")
		elseif stage == "merged" then
			t.equal(head.column ~= "done", true, "unchecked criteria must never auto-move merged issue to done")
			t.equal(move_of(person, id) ~= nil, true, "unchecked criteria must propose Done on merge")
		elseif stage == "shipped" then
			t.equal(head.column, "in_review")
		end
	end
end, { cases = 40 })

t.property("issue_link_github and link_github actions maintain a unique (repo, number) set", function(draw)
	local store = {}
	local person = t.run({ id = "person", store = store, now = "2026-11-05T10:00:00Z" })
	local run = t.run({ id = "r1", store = store, now = "2026-11-05T10:05:00Z" })
	local id = run:tool("issue_open", { title = "Link GitHub issues property" }).issue.id
	local refs = {
		{ repo = "acme/api", number = 7 },
		{ repo = "acme/api", number = 12 },
		{ repo = "acme/web", number = 99 },
	}
	local model = {}
	local steps = draw(g.integers({ min = 1, max = 10 }))
	for _ = 1, steps do
		local pick = refs[draw(g.integers({ min = 1, max = #refs }))]
		local remove = draw(g.booleans())
		local via_ui = draw(g.booleans())
		local key = pick.repo .. "#" .. tostring(pick.number)
		local ok
		if via_ui then
			local ref_str = draw(g.booleans()) and key
				or ("https://github.com/" .. pick.repo .. "/issues/" .. tostring(pick.number))
			ok = pcall(function()
				person:action("link_github", {
					issue = id,
					ref = ref_str,
					title = "Title " .. tostring(pick.number),
					remove = remove,
				})
			end)
		else
			ok = pcall(function()
				run:tool("issue_link_github", {
					id = id,
					repo = pick.repo,
					number = pick.number,
					title = "Title " .. tostring(pick.number),
					remove = remove,
				})
			end)
		end
		if remove and not model[key] then
			t.equal(ok, false, "unlinking an unlinked ref must error")
		else
			t.equal(ok, true, "linking or unlinking a linked ref must succeed")
		end
		model[key] = not remove or nil
		local actual = {}
		local count = 0
		for _, gh in ipairs(listed(person, id).github_issues or {}) do
			local k = gh.repo .. "#" .. tostring(gh.number)
			t.equal(actual[k], nil, "duplicate github issue " .. k)
			actual[k] = true
			count += 1
		end
		local expected_count = 0
		for k in pairs(model) do
			t.equal(actual[k], true, "missing linked github issue " .. k)
			expected_count += 1
		end
		t.equal(count, expected_count)
	end
end, { cases = 40 })
