local heiko = require("heiko")
local t = heiko.test
local beads = require("beads")
local time = require("time")

t.case("times read back as they were written", function()
	for _, unix in ipairs({ 0, 951782400, 1793714400, 4102444799 }) do
		t.equal(time.parse(time.iso(unix)), unix)
	end
	t.equal(time.iso(1793714400), "2026-11-03T14:00:00Z")
end)

t.case("an export reads back as every field it had, and is the same bytes again", function()
	local issues = {
		["is-1"] = {
			id = "is-1",
			title = "fix the sync",
			description = "It drops a \"quote\".",
			criteria = { { text = "it works", done = true }, { text = "it is fast", done = false } },
			type = "bug",
			priority = 1,
			column = "blocked",
			blocked = "the vendor",
			maker = "agent",
			made_in = "r1",
			runs = { "r1", "r2" },
			labels = { "phone", "sync" },
			comments = { { at = 1793714400, by = "r1", text = "line one\nline two" } },
			links = { { id = "is-2", kind = "blocks" }, { id = "is-2", kind = "related" } },
			created = 1793710000,
			updated = 1793714400,
		},
		["is-2"] = {
			id = "is-2",
			title = "later",
			description = "",
			criteria = {},
			type = "task",
			priority = 3,
			column = "done",
			maker = "person",
			runs = {},
			labels = {},
			comments = {},
			links = {},
			created = 1793700000,
			updated = 1793700500,
			closed = 1793700500,
			close_reason = "done",
		},
		["is-3"] = {
			id = "is-3",
			title = "waiting for review",
			description = "",
			criteria = {},
			type = "task",
			priority = 2,
			column = "in_review",
			maker = "person",
			runs = { "r3" },
			labels = {},
			comments = {},
			links = {},
			prs = {
				{
					repo = "heiko/heiko-agent",
					number = 42,
					url = "https://github.com/heiko/heiko-agent/pull/42",
					state = "open",
					checks = "passed",
					review = "approved",
				},
			},
			github_issues = {
				{
					repo = "heiko/heiko-agent",
					number = 18,
					title = "Spread out connection rotations",
					url = "https://github.com/heiko/heiko-agent/issues/18",
				},
			},
			created = 1793700000,
			updated = 1793700500,
		},
	}
	local text = beads.export(issues)
	t.equal(beads.import(text), issues)
	t.equal(beads.export(beads.import(text)), text)
	t.equal(string.sub(text, 1, 18), '{"id":"is-1","titl')
end)

-- beads has no board: In review is `in_progress` to it, and Ready is
-- `open`. What it has no word for rides in the line's `heiko` key.
t.case("a column beads has no word for is its nearest status, and kept beside it", function()
	local text = beads.export({
		["is-3"] = {
			id = "is-3", title = "in review", description = "", criteria = {}, type = "task", priority = 2,
			column = "in_review", maker = "agent", made_in = "r1", runs = { "r1" },
			labels = {}, comments = {}, links = {}, created = 1793700000, updated = 1793700000,
		},
	})
	t.contains(text, '"status":"in_progress"')
	t.contains(text, '"heiko":{"column":"in_review","maker":"agent","made_in":"r1","runs":["r1"]}')
	t.equal(beads.import(text)["is-3"].column, "in_review")
end)

-- A file beads itself wrote has no `heiko` key. Its statuses are the
-- columns nearest them: a deferred issue is Ready (heiko defers
-- nothing), the person made each, and an assignee, a person and not a
-- run, holds nothing: no run is the issue's.
t.case("a file beads wrote maps deferred to Ready, and an assignee to nothing", function()
	local function line(id, status, more)
		return '{"id":"' .. id .. '","title":"pick me","status":"' .. status .. '","priority":2,"issue_type":"task",'
			.. (more or "")
			.. '"created_at":"2026-11-03T14:00:00Z","updated_at":"2026-11-03T14:00:00Z"}\n'
	end
	local all = beads.import(
		line("is-1", "open", '"assignee":"alice",')
			.. line("is-2", "deferred", '"defer_until":"2026-12-01T00:00:00Z",')
			.. line("is-3", "in_progress", '"assignee":"bob",')
			.. line("is-4", "blocked", '"notes":"the vendor",')
			.. line("is-5", "closed", '"closed_at":"2026-11-04T14:00:00Z","close_reason":"done",')
	)
	local columns = {}
	for id, issue in pairs(all) do
		columns[id] = issue.column
		t.equal({ issue.maker, issue.made_in, issue.runs }, { "person", nil, {} }, id)
		t.equal({ issue.assignee, issue.defer_until, issue.status, issue.claim }, {}, id)
	end
	t.equal(columns, { ["is-1"] = "ready", ["is-2"] = "ready", ["is-3"] = "in_progress", ["is-4"] = "blocked", ["is-5"] = "done" })
	t.equal(all["is-4"].blocked, "the vendor")
	t.equal(all["is-5"].close_reason, "done")
	t.errors(function()
		beads.import(line("is-6", "open", '"heiko":{"column":"nowhere"},'))
	end, "no column `nowhere`")
	t.errors(function()
		beads.import(line("is-7", "someday"))
	end, "no status `someday`")
end)

t.case("import errors report accurate non-doubled line numbers", function()
	local text = '{"id":"is-1","title":"ok","status":"open","priority":2,"issue_type":"task",'
		.. '"created_at":"2026-11-03T14:00:00Z","updated_at":"2026-11-03T14:00:00Z"}\n'
		.. 'not-json\n'
	local ok, why = pcall(beads.import, text)
	t.equal(ok, false)
	t.equal(tostring(why), "line 2 is not an issue")
end)

t.property("beads export and import round-trip arbitrary UTF-8 issues deterministically", function(draw)
	local g = t.gen
	local count = draw(g.integers({ min = 1, max = 5 }))
	local issues = {}
	for i = 1, count do
		local id = "is-" .. i
		local column = draw(g.sampled_from({ "ready", "in_progress", "in_review", "blocked", "done" }))
		local created = draw(g.integers({ min = 1700000000, max = 1800000000 }))
		local updated = created + draw(g.integers({ min = 0, max = 10000 }))
		local issue = {
			id = id,
			title = draw(g.sampled_from({ "Fix \"quotes\"", "Line\\slash", "Café résumé", "Simple title " .. i })),
			description = draw(g.sampled_from({ "", "Line 1\nLine 2", "Has \"quotes\" & \ttabs" })),
			criteria = {},
			type = draw(g.sampled_from({ "bug", "feature", "task", "epic", "chore" })),
			priority = draw(g.integers({ min = 0, max = 4 })),
			column = column,
			maker = draw(g.sampled_from({ "person", "agent" })),
			runs = draw(g.lists(g.sampled_from({ "retry-after", "backoff", "r-é", "chat_1" }), { max = 3, unique = true })),
			labels = draw(g.lists(g.sampled_from({ "ui", "sync", "phone", "v0.1" }), { max = 3 })),
			comments = {},
			links = {},
			created = created,
			updated = updated,
		}
		if issue.maker == "agent" then
			issue.made_in = draw(g.sampled_from({ "retry-after", "r \"quoted\"" }))
		end
		if column == "blocked" then
			issue.blocked = "waiting on upstream"
		elseif column == "done" then
			issue.closed = updated
			issue.close_reason = "done"
		end
		if i > 1 and draw(g.booleans()) then
			table.insert(issue.links, { id = "is-" .. (i - 1), kind = draw(g.sampled_from({ "blocks", "related" })) })
		end
		issues[id] = issue
	end
	local exported = beads.export(issues)
	local imported = beads.import(exported)
	t.equal(imported, issues, "import matches original issues")
	t.equal(beads.export(imported), exported, "re-export is byte-identical")
end, { cases = 60 })
