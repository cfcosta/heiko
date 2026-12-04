-- What a project gives heiko of its issues outside the board: the
-- count beside Issues, and the book heiko lists what is ready and each
-- proposed move from, in the inbox (ADR 0075). The fixture `demo` is
-- what heiko's demo (crates/heiko-demo) shows of heiko-agent: the book of
-- the boards in docs/design/0075, id for id.
local heiko = require("heiko")
local t = heiko.test
local issues = require("issues")

t.case("the count beside Issues is the ready ones, and the list of them is the book's", function()
	local run = t.run({ id = "r1", now = "2026-11-05T09:00:00Z" })
	t.equal(run:project_data().nav, { detail = "0" })
	local a = run:tool("issue_create", { title = "fix the sync", priority = "P1" }).issue.id
	run:at("2026-11-05T10:00:00Z")
	run:tool("issue_create", { title = "draw the board", priority = "P0" })
	run:tool("issue_create", { title = "write the docs", blocked_by = { a } })
	local data = run:project_data()
	t.equal(data.ready, 2)
	t.equal(data.nav, { detail = "2" })
	-- Home is gone: heiko lists what is ready from the book, in the inbox.
	t.equal(data.home, nil)
	t.equal(data.inbox, nil)
	t.equal(#data.issues.issues, 3)
end)

-- The demo's project, as the boards draw it. The ids are the boards',
-- so each issue is made with its id; everything after is what happens
-- in heiko: runs start on issues, propose, and one lands. The runs are
-- the demo's own (crates/heiko-demo/src/lib.rs). retry-after is
-- heiko-agent's main chat: a conversation, on no issue, that filed two.
local function demo_run()
	local run = t.run({ id = "retry-after", project = "heiko-agent", now = "2026-11-05T03:50:00Z" })
	-- An issue with the board's id, the person's unless `born` says.
	local function issue(at, id, args, born)
		run:at("2026-11-05T" .. at .. ":00Z")
		born = born or {}
		born.id = id
		run:call(function(_, env)
			heiko.store.transact(function(store)
				issues.create(store, heiko.now(env), args, born)
			end)
		end)
	end
	local function start(at, name, id, parent)
		run:at("2026-11-05T" .. at .. ":00Z")
		t.equal(run:started({ run = name, issue = id, parent = parent, text = "Work on " .. id .. "." }), id)
	end
	-- `name` ships pull requests (moving its issue to In review).
	local function ship_prs(at, name, prs)
		local of = t.run({ id = name, project = "heiko-agent", store = run.store, now = "2026-11-05T" .. at .. ":00Z" })
		of:landed({ run = name, repos = { "heiko-agent", "heiko-plugins" }, stage = "shipped", prs = prs })
	end

	issue("03:50", "is-7a20", { title = "Spread out connection rotations with jitter" })
	start("03:51", "rotation-jitter", "is-7a20")
	issue("04:00", "is-b3e9", { title = "Add tests for every surviving mutant in heiko-ai" })
	start("04:01", "mutants-triage", "is-b3e9")
	issue("04:10", "is-14cd", { title = "Jitter on top of the hint" })
	issue("04:20", "is-6414", { title = "Retry budget per request" })
	issue("04:31", "is-3f2a", {
		title = "Honor Retry-After on 429 and 503",
		description = "Servers send Retry-After on 429 and 503, and the retry loop ignores it. The hint should win over our own backoff, capped at max_delay.",
		priority = "P1",
	})
	issue("04:35", "is-5d07", { title = "Audit WebSocket lane transitions for leaked continuations", priority = "P1" })
	start("04:36", "lane-audit", "is-5d07")
	issue("04:40", "is-8c41", { title = "Document the Luau plugin hooks and manifest schema" })
	start("04:41", "plugin-docs", "is-8c41")
	start("04:50", "backoff", "is-3f2a")
	-- What the agent found while it worked on is-3f2a.
	issue("05:02", "is-ced7", {
		title = "Log malformed headers once per run",
		description = "A proxy that sends a broken Retry-After makes the client fall back to its own backoff without a word. Log the header once per run, not once per request.",
		priority = "P3",
		found_while = "is-3f2a",
	}, { maker = "agent", made_in = "retry-after" })
	issue("05:03", "is-4e99", {
		title = "Document the header's log line",
		priority = "P1",
		found_while = "is-3f2a",
		blocked_by = { "is-ced7" },
	}, { maker = "agent", made_in = "retry-after" })
	ship_prs("05:10", "rotation-jitter", {
		{
			repo = "heiko/heiko-agent",
			number = 142,
			url = "https://github.com/heiko/heiko-agent/pull/142",
			state = "open",
			checks = "passed",
			review = "approved",
		},
		{
			repo = "heiko/heiko-plugins",
			number = 38,
			url = "https://github.com/heiko/heiko-plugins/pull/38",
			state = "open",
			checks = "passed",
			review = "approved",
		},
	})
	run:action("link_github", {
		issue = "is-7a20",
		repo = "heiko/heiko-agent",
		number = 18,
		title = "Connection storms at top of minute",
	})
	ship_prs("05:20", "mutants-triage", {
		{
			repo = "heiko/heiko-agent",
			number = 143,
			url = "https://github.com/heiko/heiko-agent/pull/143",
			state = "open",
			checks = "running",
			review = "pending",
		},
	})
	run:at("2026-11-05T05:30:00Z")
	run:landed({ run = "rotation-jitter", repos = { "heiko-agent", "heiko-plugins" } })
	return run
end

-- One line an issue of the book: its column, id, priority, maker, runs.
local function lines(book)
	local out = {}
	for _, issue in ipairs(book.issues) do
		table.insert(out, table.concat({ issue.column, issue.id, issue.priority, issue.maker, table.concat(issue.runs, "+") }, " "))
	end
	return out
end

t.case("the demo's book is the boards', id for id", function()
	local data = demo_run():project_data()
	local book = data.issues
	t.equal(lines(book), {
		"ready is-14cd P2 person ",
		"ready is-6414 P2 person ",
		"ready is-ced7 P3 agent ",
		"in_progress is-3f2a P1 person backoff",
		"in_progress is-5d07 P1 person lane-audit",
		"in_progress is-8c41 P2 person plugin-docs",
		"in_review is-7a20 P2 person rotation-jitter",
		"in_review is-b3e9 P2 person mutants-triage",
		"blocked is-4e99 P1 agent ",
	})
	local by = {}
	for _, issue in ipairs(book.issues) do
		by[issue.id] = issue
	end
	t.equal(by["is-ced7"].made_in, "retry-after")
	t.equal(by["is-ced7"].blocks, { { id = "is-4e99", title = "Document the header's log line" } })
	t.equal(by["is-4e99"].waits_on, { { id = "is-ced7", title = "Log malformed headers once per run" } })
	t.equal(by["is-4e99"].made_in, "retry-after")
	t.starts_with(by["is-3f2a"].description, "Servers send Retry-After on 429 and 503")
	-- The main chat works on no issue: no issue lists it.
	for _, issue in ipairs(book.issues) do
		t.equal(table.find(issue.runs, "retry-after"), nil, issue.id .. " lists the main chat")
	end
	-- The one move that waits: rotation-jitter landed.
	t.equal(#book.moves, 1)
	local move = book.moves[1]
	t.equal({ move.issue, move.run, move.to, move.title, move.line }, {
		"is-7a20",
		"rotation-jitter",
		"done",
		"Landed in heiko-agent and heiko-plugins",
		"Landed. Move is-7a20 to Done?",
	})
	t.equal({ move.confirm.label, move.refuse.label }, { "Move to Done", "Leave in In review" })
	t.equal(#by["is-7a20"].prs, 2)
	t.equal(by["is-7a20"].github_issues[1].number, 18)
	-- Beside Issues: the three that are ready, as the book has them.
	t.equal(data.nav, { detail = "3" })
	local titles = {}
	for _, issue in ipairs(book.issues) do
		if issue.column == "ready" then
			table.insert(titles, issue.title .. " " .. issue.priority)
		end
	end
	table.sort(titles)
	t.equal(titles, {
		"Jitter on top of the hint P2",
		"Log malformed headers once per run P3",
		"Retry budget per request P2",
	})
end)

t.case("an id that is given is taken as it is, once", function()
	local run = t.run({})
	local function make(id)
		run:call(function(_, env)
			heiko.store.transact(function(store)
				issues.create(store, heiko.now(env), { title = "a" }, { id = id })
			end)
		end)
	end
	make("is-14cd")
	t.equal(run:project_data().issues.issues[1].id, "is-14cd")
	t.errors(function()
		make("is-14cd")
	end, "there is an issue is-14cd already")
	-- The tool takes no id: the model does not choose one.
	t.equal(run:tool("issue_create", { title = "b", id = "is-0000" }).issue.id ~= "is-0000", true)
end)

t.fixture("demo", function()
	local run = demo_run()
	return {
		project_data = { ["heiko-agent"] = run:project_data() },
		pages = { ["heiko-agent"] = run:page("board", { view = "graph" }) },
	}
end)
