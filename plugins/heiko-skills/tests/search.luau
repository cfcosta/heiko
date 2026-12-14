-- Tantivy BM25 full-text search over skills via `search_skills`.
local heiko = require("heiko")
local t = heiko.test

local FILES = {
	["/mine/release-notes/SKILL.md"] = "---\nname: release-notes\ndescription: Writes release notes from git tags and commits\n---\n\nGroup commits by kind and highlight user-visible changelog entries.\n",
	["/mine/sqlite-tuning/SKILL.md"] = "---\nname: sqlite-tuning\ndescription: Optimizes SQLite WAL mode and busy timeouts\n---\n\nConfigure journal_mode WAL and busy_timeout for concurrent writers.\n",
	["/shipped/tdd/SKILL.md"] = "---\nname: tdd\ndescription: Red-green-refactor test-driven development loop\n---\n\nWrite a failing regression test first before implementing the fix.\n",
}
local ROOTS = { skills = "/mine", ["package/skills"] = "/shipped" }

t.case("search_skills ranks matching skills by BM25 across name, description, and body", function()
	local r = t.run({ files = FILES, roots = ROOTS })
	r:start({})

	local res = r:tool("search_skills", { query = "concurrent writers WAL" }, "s1")
	t.equal(#res.skills, 1)
	t.equal(res.skills[1].name, "sqlite-tuning")
	t.equal(res.skills[1].path, "/mine/sqlite-tuning/SKILL.md")
	t.equal(res.skills[1].description, "Optimizes SQLite WAL mode and busy timeouts")
	t.equal(res.skills[1].score > 0, true)

	-- Body-only match finds the shipped skill.
	local body_res = r:tool("search_skills", { query = "failing regression test" }, "s2")
	t.equal(#body_res.skills, 1)
	t.equal(body_res.skills[1].name, "tdd")
	t.equal(body_res.skills[1].path, "/shipped/tdd/SKILL.md")

	-- Step formatting shows count and table, or "no skills" when empty.
	local step = r:step("search_skills", { query = "WAL" }, res)
	t.equal(step.receipt, { heiko.ui.receipt.count(1, "skill") })
	local none = r:tool("search_skills", { query = "nonexistent_term_xyz" }, "s3")
	t.equal(#none.skills, 0)
	t.equal(r:step("search_skills", { query = "nonexistent_term_xyz" }, none), {
		receipt = { heiko.ui.receipt.measure("no skills") },
	})
end)

t.case("search_skills respects limit and lazily indexes if called before start", function()
	local r = t.run({ files = FILES, roots = ROOTS })
	local res = r:tool("search_skills", { query = "git commits test WAL", limit = 2 })
	t.equal(#res.skills <= 2, true)
	t.equal(#res.skills > 0, true)
end)
