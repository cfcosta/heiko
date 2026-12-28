-- Tantivy BM25 full-text search over local issues via `issue_search`.
local heiko = require("heiko")
local t = heiko.test
local H = require("test_helpers")

t.case("issue_search ranks matches with BM25, filters by status, and respects limit", function()
	local run = t.run({ id = "r1", now = "2026-11-05T09:00:00Z" })
	local a = run:tool("issue_create", {
		title = "Retry budget per request",
		description = "Count retry budget per request, not per connection. Retry jitter matters.",
		labels = { "networking", "retry" },
	}).issue.id
	local b = run:tool("issue_create", {
		title = "SQLite WAL busy timeout",
		description = "Raise busy_timeout to avoid transient retry failures on concurrent writes.",
		labels = { "database" },
	}).issue.id
	local c = run:tool("issue_create", {
		title = "Archived retry note",
		description = "Old retry policy cleanup.",
	}).issue.id
	H.finish(run, c, "completed")

	-- BM25 ranks `a` (mentions retry in title, description, and labels) first.
	local all_hits = run:tool("issue_search", { query = "retry" })
	t.equal(#all_hits.issues, 3)
	t.equal(all_hits.issues[1].id, a)
	t.equal(all_hits.issues[1].score > 0, true)

	-- Exact status filter narrows to only `done` or only `ready`.
	local done_only = run:tool("issue_search", { query = "retry", status = "done" })
	t.equal(H.ids(done_only.issues), { c })

	local ready_only = run:tool("issue_search", { query = "retry", status = "ready" })
	t.equal(#ready_only.issues, 2)
	t.equal(ready_only.issues[1].id, a)

	-- Limit caps returned hits.
	local limited = run:tool("issue_search", { query = "retry", limit = 1 })
	t.equal(#limited.issues, 1)
	t.equal(limited.issues[1].id, a)

	-- Matches labels and GitHub repos too.
	run:tool("issue_link_github", { id = b, repo = "acme/storage", number = 42 })
	local repo_hits = run:tool("issue_search", { query = "acme/storage" })
	t.equal(H.ids(repo_hits.issues), { b })
end)

t.case("issue_search reflects edits, moves, comments, and deletes", function()
	local run = t.run({ id = "r1", now = "2026-11-05T09:00:00Z" })
	local id = run:tool("issue_create", { title = "Initial alpha title" }).issue.id
	t.equal(H.ids(run:tool("issue_search", { query = "alpha" }).issues), { id })

	-- Update replaces indexed content.
	run:tool("issue_update", { id = id, title = "Renamed beta title" })
	t.equal(#run:tool("issue_search", { query = "alpha" }).issues, 0)
	t.equal(H.ids(run:tool("issue_search", { query = "beta" }).issues), { id })

	-- Comment text is indexed.
	run:tool("issue_comment", { id = id, text = "Investigated flamegraph bottleneck" })
	t.equal(H.ids(run:tool("issue_search", { query = "flamegraph" }).issues), { id })

	-- Triage updates indexed status.
	run:action("triage", { issue = id, to = "blocked", reason = "waiting on upstream" })
	t.equal(H.ids(run:tool("issue_search", { query = "beta", status = "blocked" }).issues), { id })
	t.equal(#run:tool("issue_search", { query = "beta", status = "ready" }).issues, 0)

	-- Undo (forget) deletes the issue from the search index.
	run:action("undo", { forget = id })
	t.equal(#run:tool("issue_search", { query = "beta" }).issues, 0)
end)

t.case("a cold index finds issues from a restored owner store", function()
	local shared = {}
	local writer = t.run({ id = "writer", store = shared, now = "2026-11-05T09:00:00Z" })
	local id = writer:tool("issue_create", {
		title = "Check fixture restoration",
		description = "Reopen with an empty search index.",
	}).issue.id

	-- Copying the committed data gives the reader a cold index.
	local reader = t.run({ id = "reader", store = heiko.values.copy(shared), now = "2026-11-05T09:05:00Z" })
	local hits = reader:tool("issue_search", { query = "restoration" })
	t.equal(H.ids(hits.issues), { id })
end)

t.case("finishing a blocker changes search results across sessions", function()
	local store = {}
	local writer = t.run({ id = "first", store = store })
	local reader = t.run({ id = "second", store = store })
	local blocker = writer:tool("issue_create", { title = "Fix the parser" }).issue.id
	local id = writer:tool("issue_create", { title = "Document syntax", blocked_by = { blocker } }).issue.id
	local function find(status)
		return H.ids(reader:tool("issue_search", { query = "syntax", status = status }).issues)
	end
	t.equal(find("blocked"), { id })
	t.equal(find("ready"), {})
	H.finish(writer, blocker, "fixed")
	t.equal(find("ready"), { id })
	t.equal(find("blocked"), {})
end)
