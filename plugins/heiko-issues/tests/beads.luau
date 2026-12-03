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
			status = "blocked",
			blocked = "the vendor",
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
			status = "closed",
			labels = {},
			comments = {},
			links = {},
			created = 1793700000,
			updated = 1793700500,
			closed = 1793700500,
			close_reason = "done",
			defer_until = 1793800000,
			assignee = "alice",
		},
	}
	local text = beads.export(issues)
	t.equal(beads.import(text), issues)
	t.equal(beads.export(beads.import(text)), text)
	t.equal(string.sub(text, 1, 18), '{"id":"is-1","titl')
end)

-- A Beads assignee is a person, not a heiko run: it is kept as the issue's
-- assignee, and claims nothing, so an open or closed issue it names is
-- not held, and a run can claim it. It made a claim whatever the status,
-- which nothing let go.
t.case("an assignee in a Beads file claims nothing", function()
	local text = '{"id":"is-7","title":"pick me","status":"open","priority":2,"issue_type":"task",'
		.. '"assignee":"alice","created_at":"2026-11-03T14:00:00Z","updated_at":"2026-11-03T14:00:00Z"}\n'
	local issue = beads.import(text)["is-7"]
	t.equal(issue.claim, nil)
	t.equal(issue.assignee, "alice")
	t.equal(issue.status, "open")
	t.equal(beads.export(beads.import(text)), beads.export({ ["is-7"] = issue }))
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
		local status = draw(g.sampled_from({ "open", "in_progress", "blocked", "closed" }))
		local created = draw(g.integers({ min = 1700000000, max = 1800000000 }))
		local updated = created + draw(g.integers({ min = 0, max = 10000 }))
		local issue = {
			id = id,
			title = draw(g.sampled_from({ "Fix \"quotes\"", "Line\\slash", "Café résumé", "Simple title " .. i })),
			description = draw(g.sampled_from({ "", "Line 1\nLine 2", "Has \"quotes\" & \ttabs" })),
			criteria = {},
			type = draw(g.sampled_from({ "bug", "feature", "task", "epic", "chore" })),
			priority = draw(g.integers({ min = 0, max = 4 })),
			status = status,
			labels = draw(g.lists(g.sampled_from({ "ui", "sync", "phone", "v0.1" }), { max = 3 })),
			comments = {},
			links = {},
			created = created,
			updated = updated,
		}
		if status == "blocked" then
			issue.blocked = "waiting on upstream"
		elseif status == "closed" then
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
