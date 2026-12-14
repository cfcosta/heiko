-- Tantivy BM25 full-text search over todos via `todo_search`.
local heiko = require("heiko")
local t = heiko.test

t.case("todo_search indexes todos on write/update/complete and filters by status", function()
	local run = t.run({ id = "r1" })
	run:tool("todo_write", {
		steps = {
			{ text = "Profile Tantivy indexing latency", status = "done" },
			{ text = "Wire Tantivy BM25 search into todo plugin", status = "in_progress" },
			{ text = "Write regression tests for status filtering", status = "pending" },
		},
	}, "c1")

	local all = run:tool("todo_search", { query = "Tantivy" }, "s1")
	t.equal(#all.todos, 2)
	t.equal(all.todos[1].run_id, "r1")
	t.equal(all.todos[1].score > 0, true)

	local done_only = run:tool("todo_search", { query = "Tantivy", status = "done" }, "s2")
	t.equal(#done_only.todos, 1)
	t.equal(done_only.todos[1].id, "r1:1")
	t.equal(done_only.todos[1].title, "Profile Tantivy indexing latency")
	t.equal(done_only.todos[1].status, "done")

	local in_prog = run:tool("todo_search", { query = "Tantivy", status = "in_progress" }, "s3")
	t.equal(#in_prog.todos, 1)
	t.equal(in_prog.todos[1].id, "r1:2")

	-- Updating and shrinking the list updates statuses and removes dropped slots.
	run:tool("todo_write", {
		steps = {
			{ text = "Profile Tantivy indexing latency", status = "done" },
			{ text = "Wire Tantivy BM25 search into todo plugin", status = "done" },
		},
	}, "c2")
	t.equal(#run:tool("todo_search", { query = "regression" }).todos, 0)
	t.equal(#run:tool("todo_search", { query = "Tantivy", status = "done" }).todos, 2)
	t.equal(#run:tool("todo_search", { query = "Tantivy", status = "in_progress" }).todos, 0)

	-- Limit caps results.
	local limited = run:tool("todo_search", { query = "Tantivy", limit = 1 })
	t.equal(#limited.todos, 1)

	-- Step receipt renders cleanly for hits and empty results.
	t.equal(run:step("todo_search", { query = "Tantivy" }, done_only).receipt, {
		heiko.ui.receipt.count(1, "todo"),
	})
	local none = run:tool("todo_search", { query = "nonexistent_term_xyz" })
	t.equal(#none.todos, 0)
	t.equal(run:step("todo_search", { query = "nonexistent_term_xyz" }, none), {
		receipt = { heiko.ui.receipt.measure("no todos") },
	})
end)

t.case("todo_search finds todos across multiple runs in the same project", function()
	local r1 = t.run({ id = "run-alpha", search_scope = "proj-shared" })
	local r2 = t.run({ id = "run-beta", search_scope = "proj-shared" })
	r1:tool("todo_write", { steps = { { text = "Deploy canary release", status = "done" } } })
	r2:tool("todo_write", { steps = { { text = "Verify canary metrics", status = "in_progress" } } })

	local hits = r2:tool("todo_search", { query = "canary" })
	t.equal(#hits.todos, 2)
	local seen = {}
	for _, item in ipairs(hits.todos) do
		seen[item.run_id] = true
	end
	t.equal(seen["run-alpha"], true)
	t.equal(seen["run-beta"], true)
end)
