-- heiko-pr-draft tests (ADR 0070): deterministic pins and Hegel property tests
-- for PR title normalization, test-count extraction, and branch composition.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local draft = require("draft")

t.case("pr_title capitalizes, strips trailing periods, and defaults when empty", function()
	t.equal(draft.pr_title("write c, please."), "Write c, please")
	t.equal(draft.pr_title("  \nsecond line"), "Changes from heiko")
	t.equal(draft.pr_title("fix bug...\nmore details"), "Fix bug")
	local long = string.rep("a", 80)
	t.equal(draft.pr_title(long), "A" .. string.rep("a", 70) .. "…")
	t.equal(utf8.len(draft.pr_title(long)), 72)
end)

t.case("tests_passed finds numeric passed counts", function()
	t.equal(draft.tests_passed("All done: 14 passed, 0 failed."), "14 tests passed")
	t.equal(draft.tests_passed("(42) passed!"), "42 tests passed")
	t.equal(draft.tests_passed("nothing failed"), nil)
	t.equal(draft.tests_passed("cargo nextest run (14 passed, 4 new)."), "14 tests passed, 4 new")
	t.equal(draft.tests_passed("14 passed, 4 failed"), "14 tests passed")
end)

t.case("pr_draft hook composes expected draft fields", function()
	local r = t.run({})
	local out = r:pr_draft({
		repo = "acme/widget",
		base = "main",
		run_id = "run-1234567890",
		run_title = "Write c",
		slug = "write-c-please",
		prompt = "write c, please.",
		answer = "Added c.txt. 7 passed.",
		turns = 3,
		changed = 1,
		commits = { { title = "feat: add c", added = 1, removed = 0 } },
	})
	t.equal(out.head, "heiko/write-c-please-567890")
	t.equal(out.title, "Write c, please")
	t.equal(out.summary, "1 file over 3 turns")
	t.equal(out.tests, "7 tests passed")
	t.equal(out.body, "Added c.txt. 7 passed.\n\n---\nMade with heiko from run `run-1234567890`.")
	t.equal(out.draft, false)
	t.equal(out.keep_pushing, true)
end)

t.case("pr_draft embeds issue id, Closes refs, and sibling repositories when provided", function()
	local r = t.run({})
	local out = r:pr_draft({
		repo = "acme/api",
		base = "main",
		run_id = "run-abcdef123456",
		run_title = "Auth token sync",
		slug = "auth-token-sync",
		prompt = "sync auth tokens across api and web",
		answer = "Implemented token refresh. 12 passed.",
		turns = 4,
		changed = 3,
		commits = {},
		issue_id = "is-42",
		issue_title = "Sync auth tokens across services",
		closes = { "acme/api#19" },
		sibling_repos = { "acme/web" },
	})
	t.equal(out.head, "heiko/is-42-auth-token-sync")
	t.equal(out.title, "Sync auth tokens across services")
	t.equal(string.find(out.body, "Closes acme/api#19", 1, true) ~= nil, true, out.body)
	t.equal(string.find(out.body, "Paired repositories in this change set: `acme/web`.", 1, true) ~= nil, true, out.body)
	t.equal(string.find(out.body, "(issue `is-42`)", 1, true) ~= nil, true, out.body)
end)

t.property("pr_title never exceeds 72 chars, has no trailing period, and is never empty", function(draw)
	local text = draw(g.text({ max = 160 }))
	local title = draft.pr_title(text)
	t.equal(title ~= "", true)
	local len = utf8.len(title)
	t.equal(len ~= nil and len <= 72, true)
	t.equal(string.sub(title, -1) ~= ".", true)
end, { cases = 60 })

t.property("compose always starts head with heiko/ and embeds run_id in body", function(draw)
	local slug = draw(g.from_regex("[a-z0-9-]{1,20}"))
	local run_id = draw(g.from_regex("[a-f0-9]{6,16}"))
	local turns = draw(g.integers({ min = 0, max = 50 }))
	local changed = draw(g.integers({ min = 0, max = 100 }))
	local out = draft.compose({
		repo = "acme/app",
		base = "main",
		run_id = run_id,
		run_title = "Task",
		slug = slug,
		prompt = "ship feature",
		answer = "Done.",
		turns = turns,
		changed = changed,
		commits = {},
	})
	t.equal(out.head, "heiko/" .. slug .. "-" .. string.sub(run_id, -6))
	t.equal(string.find(out.body, run_id, 1, true) ~= nil, true)
	t.equal(out.summary, heiko.count.plural(changed, "file") .. " over " .. heiko.count.plural(turns, "turn"))
end, { cases = 50 })
