-- Full-text BM25 search (`heiko.search`, `heiko.search.app`, `heiko.search.of`)
-- backed by RAM Tantivy in `heiko-plugin test`.
local heiko = require("heiko")
local t = heiko.test

t.case("heiko.search supports multi-field upsert, update, delete, BM25 ranking, fields, filter, and namespace", function()
	local run = t.run({})

	local hits = run:call(function()
		heiko.search.upsert("doc-1", {
			title = "SQLite WAL tuning",
			body = "Set busy_timeout to 5000ms for concurrent writers.",
			tags = { "sqlite", "database" },
			status = "open",
		})
		heiko.search.upsert("doc-2", {
			title = "Tantivy BM25 search",
			body = "Tantivy indexes documents with BM25 ranking and fast snippets. Tantivy is fast.",
			tags = { "search", "rust" },
			status = "open",
		})
		heiko.search.upsert("doc-3", {
			title = "Archived search note",
			body = "Old Tantivy note that is closed.",
			tags = { "search" },
			status = "closed",
		})

		local all_tantivy = heiko.search.query("Tantivy", { limit = 5 })
		local open_only = heiko.search.query("Tantivy", { filter = { status = "open" } })
		local title_only = heiko.search.query("snippets", { fields = { "title" } })
		local body_only = heiko.search.query("snippets", { fields = { "body" } })
		local tag_filtered = heiko.search.query("writers", { filter = { tags = "sqlite" } })

		-- Update doc-2 and delete doc-3.
		heiko.search.upsert("doc-2", {
			title = "Updated title",
			body = "Completely replaced content about jujutsu workspaces.",
			tags = { "vcs" },
			status = "open",
		})
		heiko.search.delete("doc-3")

		local after_update_old = heiko.search.query("Tantivy")
		local after_update_new = heiko.search.query("jujutsu workspaces")

		-- Namespaces isolate documents and clear/reindex independently.
		local skills = heiko.search.namespace("skills")
		local issues = heiko.search.namespace("issues")
		skills.upsert("s1", { title = "Rust proptest", body = "Property testing in Rust" })
		issues.upsert("i1", { title = "Rust crash", body = "Fix crash in Rust parser" })

		local skill_hits = skills.query("Rust")
		local issue_hits = issues.query("Rust")
		skills.clear()
		local skill_after_clear = skills.query("Rust")
		local issue_after_clear = issues.query("Rust")

		-- Reindex replaces all docs in a namespace in one batch.
		issues.reindex({
			{ id = "i2", fields = { title = "New issue", body = "Freshly reindexed" } },
		})
		local reindexed_old = issues.query("crash")
		local reindexed_new = issues.query("Freshly")

		-- Special characters and empty queries never error.
		local empty_hits = heiko.search.query("")
		local punct_hits = heiko.search.query("::: () [] \"*\" +-\\")

		return {
			all_tantivy = all_tantivy,
			open_only = open_only,
			title_only = title_only,
			body_only = body_only,
			tag_filtered = tag_filtered,
			after_update_old = after_update_old,
			after_update_new = after_update_new,
			skill_hits = skill_hits,
			issue_hits = issue_hits,
			skill_after_clear = skill_after_clear,
			issue_after_clear = issue_after_clear,
			reindexed_old = reindexed_old,
			reindexed_new = reindexed_new,
			empty_hits = empty_hits,
			punct_hits = punct_hits,
		}
	end)

	t.equal(#hits.all_tantivy, 2)
	t.equal(hits.all_tantivy[1].id, "doc-2", "doc-2 mentions Tantivy more often and ranks first")
	t.equal(#hits.open_only, 1)
	t.equal(hits.open_only[1].id, "doc-2")
	t.equal(#hits.title_only, 0, "snippets only appears in body, not title")
	t.equal(#hits.body_only, 1)
	t.equal(hits.body_only[1].id, "doc-2")
	t.equal(#hits.tag_filtered, 1)
	t.equal(hits.tag_filtered[1].id, "doc-1")
	t.equal(#hits.after_update_old, 0)
	t.equal(#hits.after_update_new, 1)
	t.equal(hits.after_update_new[1].id, "doc-2")
	t.equal(#hits.skill_hits, 1)
	t.equal(hits.skill_hits[1].id, "s1")
	t.equal(#hits.issue_hits, 1)
	t.equal(hits.issue_hits[1].id, "i1")
	t.equal(#hits.skill_after_clear, 0)
	t.equal(#hits.issue_after_clear, 1)
	t.equal(#hits.reindexed_old, 0)
	t.equal(#hits.reindexed_new, 1)
	t.equal(hits.reindexed_new[1].id, "i2")
	t.equal(#hits.empty_hits, 0)
	t.equal(#hits.punct_hits, 0)
end)

t.case("a shared store reopens only its own owner and app indexes", function()
	local backing = {}
	local function session(owner, store)
		return t.run({ owner = owner, store = store, app_store = backing })
	end
	session("alice", backing):call(function()
		heiko.search.upsert("mine", { text = "thread" })
		heiko.search.app.upsert("shared", { text = "thread" })
	end)
	local function matches(owner, store)
		return session(owner, store):call(function()
			return { #heiko.search.query("thread"), #heiko.search.app.query("thread") }
		end)
	end
	t.equal(matches("alice", backing), { 1, 1 })
	t.equal(matches("bob", backing), { 0, 1 })
	t.equal(matches("alice", {}), { 0, 1 })
end)

local same_store = {}
t.property("generated cases release their search indexes", function(draw)
	local run = t.run({ store = same_store })
	local name = tostring(draw(t.gen.integers({ min = 1, max = 50 })))
	run:call(function()
		t.equal(#heiko.search.query("earlier"), 0)
		heiko.search.upsert(name, { text = "earlier" })
		t.equal(#heiko.search.query("earlier"), 1)
	end)
end, { cases = 4 })

t.case("query_at uses the requested scope and revision and leaves ordinary search alone", function()
	local builds = 0
	local function lookup(handle, revision, id)
		return handle.query_at(revision, function()
			builds += 1
			return { { id = id, fields = { title = "orchard" } } }
		end, "orchard")[1].id
	end
	t.run({}):call(function()
		local notes = heiko.search.namespace("notes")
		notes.upsert("ordinary", { title = "orchard" })
		t.equal(lookup(notes, 1, "one"), "one")
		t.equal(lookup(notes, 1, "unused"), "one")
		t.equal(builds, 1)
		t.equal(lookup(notes, 2, "two"), "two")
		t.equal(lookup(heiko.search.namespace("ideas"), 2, "different"), "different")
		t.equal(lookup(heiko.search.app.namespace("ideas"), 2, "shared"), "shared")
		t.equal(builds, 4)
		t.equal(notes.query("orchard")[1].id, "ordinary")
	end)
end)
