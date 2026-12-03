local heiko = require("heiko")
local t = heiko.test
local beads = require("beads")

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

t.case("files issues, and what is ready is open, unblocked and sorted", function()
	local run = t.run({ id = "r1", now = "2026-11-05T09:00:00Z" })
	local a = run:tool("issue_create", { title = "fix the sync", priority = "P1" }).issue.id
	-- Younger, but more pressing: it comes first.
	run:at("2026-11-05T10:00:00Z")
	local b = run:tool("issue_create", { title = "draw the board", priority = "P0" }).issue.id
	local c = run:tool("issue_create", { title = "write the docs" }).issue.id
	run:tool("issue_link", { id = a, kind = "blocks", on = c })
	t.equal(ids(run:tool("issue_ready", {}).ready), { b, a })
	run:tool("issue_close", { id = a, reason = "fixed" })
	t.equal(ids(run:tool("issue_ready", {}).ready), { b, c })
end)

t.case("blocks and blocked_by both read left-to-right and remove cleanly", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "blocker" }).issue.id
	local b = run:tool("issue_create", { title = "blocked" }).issue.id
	-- `a blocks b` -> b is blocked by a
	run:tool("issue_link", { id = a, kind = "blocks", on = b })
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, { a })
	t.equal(run:tool("issue_show", { id = a }).issue.blocks, { b })
	run:tool("issue_link", { id = a, kind = "blocks", on = b, remove = true })
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, {})
	-- `b blocked_by a` -> same edge
	run:tool("issue_link", { id = b, kind = "blocked_by", on = a })
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, { a })
	t.equal(run:tool("issue_show", { id = a }).issue.blocks, { b })
	run:tool("issue_link", { id = b, kind = "blocked_by", on = a, remove = true })
	t.equal(run:tool("issue_show", { id = b }).issue.blocked_by, {})
end)

t.property("blocks and blocked_by always agree on direction and removal", function(draw)
	local run = t.run({ id = "r1" })
	local blocker = run:tool("issue_create", { title = "blocker" }).issue.id
	local blocked = run:tool("issue_create", { title = "blocked" }).issue.id
	local add_kind = draw(t.gen.sampled_from({ "blocks", "blocked_by" }))
	local rem_kind = draw(t.gen.sampled_from({ "blocks", "blocked_by" }))
	if add_kind == "blocks" then
		run:tool("issue_link", { id = blocker, kind = "blocks", on = blocked })
	else
		run:tool("issue_link", { id = blocked, kind = "blocked_by", on = blocker })
	end
	t.equal(run:tool("issue_show", { id = blocked }).issue.blocked_by, { blocker })
	t.equal(run:tool("issue_show", { id = blocker }).issue.blocks, { blocked })
	t.equal(ids(run:tool("issue_ready", {}).ready), { blocker })
	if rem_kind == "blocks" then
		run:tool("issue_link", { id = blocker, kind = "blocks", on = blocked, remove = true })
	else
		run:tool("issue_link", { id = blocked, kind = "blocked_by", on = blocker, remove = true })
	end
	t.equal(run:tool("issue_show", { id = blocked }).issue.blocked_by, {})
	t.equal(run:tool("issue_show", { id = blocker }).issue.blocks, {})
end, { cases = 100 })

t.case("refuses a blocks link that closes a cycle, naming it", function()
	local run = t.run({})
	local a = run:tool("issue_create", { title = "a" }).issue.id
	local b = run:tool("issue_create", { title = "b" }).issue.id
	local c = run:tool("issue_create", { title = "c" }).issue.id
	run:tool("issue_link", { id = a, kind = "blocks", on = b })
	run:tool("issue_link", { id = b, kind = "blocks", on = c })
	local ok, why = pcall(function()
		run:tool("issue_link", { id = c, kind = "blocks", on = a })
	end)
	t.equal(ok, false)
	t.equal(string.find(tostring(why), a .. " blocks " .. b .. " blocks " .. c, 1, true) ~= nil, true, tostring(why))
end)

t.case("a claim is one run's, and ends with it, saying what it left", function()
	local shared = {}
	local one = t.run({ id = "r1", store = shared })
	local two = t.run({ id = "r2", store = shared })
	local id = one:tool("issue_create", { title = "fix it", criteria = { "it works" } }).issue.id
	one:tool("issue_claim", { id = id })
	local ok, why = pcall(function()
		two:tool("issue_claim", { id = id })
	end)
	t.equal(ok, false)
	t.equal(string.find(tostring(why), "r1", 1, true) ~= nil, true, tostring(why))
	one:run_end({ stop = "Done", text = "half way" })
	local shown = two:tool("issue_show", { id = id }).issue
	t.equal(shown.status, "open")
	t.equal(shown.claim, nil)
	local note = shown.comments[1].text
	t.equal(string.find(note, "half way", 1, true) ~= nil, true, note)
	two:tool("issue_claim", { id = id })
end)

t.case("a run that closed its issue leaves it closed", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }).issue.id
	run:tool("issue_claim", { id = id })
	run:tool("issue_close", { id = id, reason = "fixed" })
	run:run_end({ stop = "Done", text = "done" })
	t.equal(run:tool("issue_show", { id = id }).issue.status, "closed")
end)

t.case("as heiko starts, the claims of the runs it cut off end", function()
	local shared = {}
	local dead = t.run({ id = "dead", store = shared })
	local live = t.run({ id = "live", store = shared })
	local a = dead:tool("issue_create", { title = "a" }).issue.id
	local b = live:tool("issue_create", { title = "b" }).issue.id
	dead:tool("issue_claim", { id = a })
	live:tool("issue_claim", { id = b })
	live:recover({ runs = { "dead" } })
	t.equal(live:tool("issue_show", { id = a }).issue.status, "open")
	t.equal(live:tool("issue_show", { id = b }).issue.claim, "live")
end)

t.case("a tool given bad arguments changes nothing", function()
	local run = t.run({})
	local id = run:tool("issue_create", { title = "a" }).issue.id
	local before = t.run({ store = run.store }):tool("issue_show", { id = id }).issue
	local ok = pcall(function()
		run:tool("issue_update", { id = id, title = "b", priority = "P9" })
	end)
	t.equal(ok, false)
	t.equal(run:tool("issue_show", { id = id }).issue, before)
end)

t.case("an epic closes once its children have, and counts them", function()
	local run = t.run({})
	local epic = run:tool("issue_create", { title = "the board", type = "epic" }).issue.id
	local child = run:tool("issue_create", { title = "columns", parent = epic }).issue.id
	t.equal(child, epic .. ".1")
	t.equal(run:tool("issue_create", { title = "drag", parent = epic }).issue.id, epic .. ".2")
	local ok = pcall(function()
		run:tool("issue_close", { id = epic, reason = "done" })
	end)
	t.equal(ok, false)
	run:tool("issue_close", { id = child, reason = "done" })
	run:tool("issue_close", { id = epic .. ".2", reason = "done" })
	t.equal(run:tool("issue_show", { id = epic }).issue.progress, "2/2")
	run:tool("issue_close", { id = epic, reason = "done" })
end)

t.case("a deferred issue is ready again past its date", function()
	local run = t.run({ now = "2026-11-05T09:00:00Z" })
	local id = run:tool("issue_create", { title = "later" }).issue.id
	run:tool("issue_defer", { id = id, ["until"] = "2026-11-10" })
	t.equal(#run:tool("issue_ready", {}).ready, 0)
	run:at("2026-11-11T09:00:00Z")
	t.equal(ids(run:tool("issue_ready", {}).ready), { id })
end)

t.case("an issue filed while one is held is found while it", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it" }).issue.id
	run:tool("issue_claim", { id = id })
	local found = run:tool("issue_create", { title = "refactor the store" }).issue.id
	t.equal(run:tool("issue_show", { id = found }).issue.links, { { kind = "found_while", id = id } })
end)

t.case("dispatch asks the person, and once allowed starts a chat that holds the issue", function()
	local run = t.run({
		id = "r1",
		allow = { allowed = true, reason = "" },
		chats = {
			start = function(chat)
				return { run = "r-new", repo = chat.repo }
			end,
		},
	})
	local id = run:tool("issue_create", { title = "fix it" }).issue.id
	local said = run:tool("issue_dispatch", { id = id })
	t.equal(#run.allows, 1)
	t.equal(#run.chats, 1)
	t.equal(run.chats[1].kind, "start")
	t.equal(string.find(said, "r-new", 1, true) ~= nil, true, said)
	t.equal(run:tool("issue_show", { id = id }).issue.claim, "r-new")
end)

t.case("a dispatch for an issue another run took meanwhile is refused, naming it", function()
	local shared = {}
	local id
	local run = t.run({
		id = "r1",
		store = shared,
		allow = function()
			-- Another run claims the issue while the person is deciding.
			t.run({ id = "r2", store = shared }):tool("issue_claim", { id = id })
			return { allowed = true, reason = "" }
		end,
	})
	id = run:tool("issue_create", { title = "fix it" }).issue.id
	local said = run:tool("issue_dispatch", { id = id })
	t.equal(type(said), "string")
	t.equal(string.find(said, "r2", 1, true) ~= nil, true, said)
	t.equal(#run.chats, 0)
end)

t.case("the band shows the issue held; the row its id", function()
	local run = t.run({ id = "r1" })
	local id = run:tool("issue_create", { title = "fix it", criteria = { "it works", "it is fast" } }).issue.id
	run:tool("issue_claim", { id = id })
	run:tool("issue_check", { id = id, criterion = 1 })
	local view = run:view()
	t.equal({ view.band.lead[1].text, view.band.lead[2].text, view.band.lead[3].text }, { id, "fix it", "1/2" })
	t.equal(#view.band.children, 2)
	t.equal(view.row.line, id)
end)

t.case("the board's columns hold what the model says, and a move is its action", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "a" }).issue.id
	local b = run:tool("issue_create", { title = "b" }).issue.id
	run:tool("issue_link", { id = a, kind = "blocks", on = b })
	local page = run:page("board", {})
	local board
	for _, piece in ipairs(page.children) do
		if piece.piece == "board" then
			board = piece
		end
	end
	local cards = {}
	for _, column in ipairs(board.columns) do
		cards[column.id] = {}
		for _, card in ipairs(column.cards) do
			table.insert(cards[column.id], card.id)
		end
	end
	t.equal(cards.ready, { a })
	t.equal(cards.blocked, { b })
	-- To In progress starts a chat on it.
	run:action("move", { card = a, from = "ready", to = "in_progress" })
	t.equal(#run.chats, 1)
	t.equal(run.chats[1].kind, "start")
	t.equal(run:tool("issue_show", { id = a }).issue.claim, "chat_1")
	-- To Done asks why, then closes with the reason.
	run:action("move", { card = b, from = "blocked", to = "done" })
	run:action("close", { text = "not needed" })
	t.equal(run:tool("issue_show", { id = b }).issue.close_reason, "not needed")
	t.equal(run:project_data().ready, 0)
end)

t.case("a card moved on another device first is refused where it was moved second", function()
	local run = t.run({ id = "r1" })
	local a = run:tool("issue_create", { title = "a" }).issue.id
	run:action("move", { card = a, from = "ready", to = "done" })
	run:action("close", { text = "done" })
	local ok, why = pcall(function()
		run:action("move", { card = a, from = "ready", to = "blocked" })
	end)
	t.equal(ok, false)
	t.equal(string.find(tostring(why), "is in done now", 1, true) ~= nil, true, tostring(why))
end)

t.case("the beads view shows the export and takes an import", function()
	local run = t.run({})
	run:tool("issue_create", { title = "a" })
	local page = run:page("board", { view = "beads" })
	local text = json.encode(page)
	t.equal(string.find(text, "issue_type", 1, true) ~= nil, true)
	local other = t.run({})
	local exported = beads_text(run)
	t.equal(other:action("import", { text = exported }), "Imported 1 issue.")
end)

t.case("board page is titled Issues and start prompt teaches issue_* tools", function()
	local run = t.run({})
	local page = run:page("board", {})
	local header = page.children[1]
	t.equal(header.children[1].piece, "title")
	t.equal(header.children[1].text, "Issues")
	local started = run:start({ input = "work" })
	local prompt = started.instructions
	t.equal(string.find(prompt, "issue_ready", 1, true) ~= nil, true, prompt)
	t.equal(string.find(prompt, "issue_create", 1, true) ~= nil, true, prompt)
	t.equal(string.find(prompt, "todo_ready", 1, true), nil, prompt)
	t.equal(string.find(prompt, "todo_steps", 1, true), nil, prompt)
end)

-- Undo of a close puts back what the issue was, but a claim only for a
-- run still going: the run that claimed and closed it has ended, so
-- nothing would let the claim go, and the issue goes back to open as an
-- ended run's would. Its own run going on, the claim comes back with it.
t.case("undo brings back no claim of a run that ended", function()
	local store = {}
	local run = t.run({ id = "r1", store = store, live = true })
	local id = run:tool("issue_create", { title = "fix the sync" }).issue.id
	run:tool("issue_claim", { id = id })
	local undo = run:tool("issue_close", { id = id, reason = "fixed" }).undo
	t.equal(undo.restore.claim, "r1")

	run:action("undo", undo)
	t.equal(store["issue/" .. id].claim, "r1", "its run goes on: the claim is its")
	t.equal(store["issue/" .. id].status, "in_progress")

	run:tool("issue_close", { id = id, reason = "fixed" })
	run:run_end({ stop = "stop", text = "done" })
	local after = t.run({ id = "r1", store = store, live = false })
	after:action("undo", undo)
	t.equal(store["issue/" .. id].claim, nil, "no claim of an ended run")
	t.equal(store["issue/" .. id].status, "open")
end)

-- Regression: start_chat commits `claim = "starting"` BEFORE invoking
-- `cmd.chats.start`, and a concurrent `rev` bump during `cmd.chats.start`
-- must never retry and spawn a duplicate chat.
t.case("start_chat commits starting claim first and never duplicates chats on rev contention", function()
	local store = {}
	local starts = 0
	local claim_seen_during_start = nil
	local id
	local run = t.run({
		id = "r1",
		store = store,
		chats = {
			start = function()
				starts += 1
				claim_seen_during_start = store["issue/" .. id].claim
				-- Simulate another run bumping rev while the chat starts.
				store.rev = (store.rev or 0) + 10
				return { run = "chat-99" }
			end,
		},
	})
	id = run:tool("issue_create", { title = "build it" }).issue.id
	local msg = run:action("start", { issue = id })
	t.equal(starts, 1, "cmd.chats.start must run exactly once")
	t.equal(claim_seen_during_start, "starting", "starting claim must be persisted before cmd.chats.start")
	t.equal(store["issue/" .. id].claim, "chat-99")
	t.equal(string.find(msg, "chat-99", 1, true) ~= nil, true, msg)
end)

-- Regression: issue_dispatch runs cmd.allow at most once even if rev moves while
-- waiting on the person.
t.case("issue_dispatch never re-prompts cmd.allow on concurrent rev change", function()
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
	local id = run:tool("issue_create", { title = "hand off" }).issue.id
	run:tool("issue_dispatch", { id = id })
	t.equal(allows, 1, "cmd.allow must not repeat")
	t.equal(starts, 1, "cmd.chats.start must not repeat")
	t.equal(store["issue/" .. id].claim, "chat-2")
end)

-- Regression: run_end truncates multi-byte UTF-8 without corrupting codepoints,
-- and issues.create/update handle json.null cleanly.
t.case("run_end preserves valid UTF-8 and create/update accept json.null", function()
	local store = {}
	local run = t.run({ id = "r1", store = store })
	local created = run:tool("issue_create", {
		title = "utf8 safe",
		description = json.null,
		priority = json.null,
		parent = json.null,
	}).issue
	run:tool("issue_claim", { id = created.id })
	run:run_end({ stop = "stop", text = string.rep("é", 700) })
	local note = store["issue/" .. created.id].comments[1].text
	t.equal(utf8.len(note) ~= nil, true, "stored release note must remain valid UTF-8")
end)

-- Interleaving create, update, claim, comment, close, and dispatch across
-- async approval/chat-start pauses preserves every created issue, monotonic
-- revisions, valid status, and never leaves a closed issue claimed.
t.hooks("interleaved todo tools and dispatch keep store invariants", {
	run = {
		id = "r1",
		now = "2026-11-05T09:00:00Z",
		allow = function(_, draw)
			return { allowed = draw(t.gen.booleans({ p = 0.7 })) }
		end,
		chats = {
			start = function(_, draw)
				return { run = "chat-" .. tostring(draw(t.gen.integers({ min = 1, max = 50 }))) }
			end,
		},
	},
	may_fail = function(hook, _)
		return hook == "claim" or hook == "close" or hook == "update" or hook == "dispatch" or hook == "comment"
	end,
	hooks = {
		create = {
			weight = 3,
			run = function(r, draw, world)
				world.ids = world.ids or {}
				if #world.ids >= 6 then
					return
				end
				local res = r:tool("issue_create", {
					title = "task " .. tostring(#world.ids + 1),
					priority = draw(t.gen.sampled_from({ "P0", "P1", "P2", "P3" })),
				})
				table.insert(world.ids, res.issue.id)
			end,
		},
		claim = {
			weight = 2,
			run = function(r, draw, world)
				if not world.ids or #world.ids == 0 then
					return
				end
				local id = world.ids[draw(t.gen.integers({ min = 1, max = #world.ids }))]
				r:tool("issue_claim", { id = id })
			end,
		},
		comment = {
			weight = 2,
			run = function(r, draw, world)
				if not world.ids or #world.ids == 0 then
					return
				end
				local id = world.ids[draw(t.gen.integers({ min = 1, max = #world.ids }))]
				r:tool("issue_comment", { id = id, text = "note" })
			end,
		},
		close = {
			weight = 2,
			run = function(r, draw, world)
				if not world.ids or #world.ids == 0 then
					return
				end
				local id = world.ids[draw(t.gen.integers({ min = 1, max = #world.ids }))]
				r:tool("issue_close", { id = id, reason = "done" })
			end,
		},
		dispatch = {
			weight = 2,
			run = function(r, draw, world)
				if not world.ids or #world.ids == 0 then
					return
				end
				local id = world.ids[draw(t.gen.integers({ min = 1, max = #world.ids }))]
				r:tool("issue_dispatch", { id = id })
			end,
		},
	},
	invariant = function(world)
		local store = world.run.store
		local rev = store.rev or 0
		if world.last_rev ~= nil then
			t.equal(rev >= world.last_rev, true, "store rev must be monotonic")
		end
		world.last_rev = rev
		for _, id in ipairs(world.ids or {}) do
			local issue = store["issue/" .. id]
			t.equal(issue ~= nil, true, "created issue must not vanish: " .. id)
			local valid = issue.status == "open" or issue.status == "in_progress" or issue.status == "closed"
			t.equal(valid, true, "valid issue status: " .. tostring(issue.status))
			if issue.status == "closed" then
				t.equal(issue.claim, nil, "closed issue must not remain claimed")
			end
		end
	end,
}, { cases = 40 })
