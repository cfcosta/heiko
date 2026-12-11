-- What heiko-issues draws, in a real window at the desktop's and a
-- phone's size: its own pages (the graph and the beads export), and the
-- demo's screens of issues that heiko draws from the book.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

-- A project with two epics, children that block each other, and issues
-- in every column.
local function world()
	local run = t.run({ id = "r1" })
	local epic = run:tool("issue_create", { title = "Honor Retry-After on 429 and 503", type = "epic" }).issue.id
	local parse = run:tool("issue_create", { title = "Parse the header as seconds or a date", parent = epic }).issue.id
	local cap = run:tool("issue_create", { title = "Cap the wait at the policy's longest delay", parent = epic, blocked_by = { parse } }).issue.id
	run:tool("issue_create", { title = "Add tests against the fake server", parent = epic, blocked_by = { parse, cap } })
	run:tool("issue_create", { title = "A second epic, with a long title that has to wrap on a phone", type = "epic" })
	run:started({ run = "r1", issue = parse, text = "Work on it." })
	run:tool("issue_propose", { id = parse, to = "done", reason = "It parses both." })
	local moves = run:project_data().issues.moves
	run:action(moves[1].confirm.action, moves[1].confirm.args)
	return run
end

local SIZES = { "desktop", "phone" }

t.screen("the graph and the beads export lay out cleanly on the desktop and a phone", function(app)
	local run = world()
	local empty = t.run({})
	for _, size in ipairs(SIZES) do
		app[size](app)
		for _, view in ipairs({ "graph", "beads" }) do
			app:render_tree(run:page("board", { view = view }))
			app:assert_layout_clean()
			app:render_tree(empty:page("board", { view = view }))
			app:assert_layout_clean()
		end
	end
end)

t.screen("the band over a run's composer lays out cleanly on the desktop and a phone", function(app)
	local run = world()
	local id = run:project_data().issues.issues[1].id
	run:tool("issue_update", { id = id, criteria = { "It parses seconds", "It parses an HTTP date, even one a proxy rewrote on the way" } })
	local of = t.run({ id = "r9", store = run.store })
	of:started({ run = "r9", issue = id, text = "Work on it." })
	of:tool("issue_check", { id = id, criterion = 1 })
	of:tool("issue_create", { title = "Found on the way" })
	for _, size in ipairs(SIZES) do
		app[size](app)
		app:render_tree(of:view().band)
		app:assert_layout_clean()
	end
end)

-- The screens heiko draws of issues, in its demo, from this plugin's
-- book (fixtures/demo.json). Each that the demo has is opened at both
-- sizes; one it does not have yet is noted, and skipped.
local SCREENS = { "issues-board", "issues-list", "issue", "issue-pr", "issue-empty", "issue-edit", "new-run", "issue-move", "run-investigating" }

t.screen("the demo's screens of issues lay out cleanly on the desktop and a phone", function(app)
	local has = {}
	for _, screen in ipairs(app.screens()) do
		has[type(screen) == "table" and (screen.name or screen.id) or screen] = true
	end
	-- Every screen at both sizes, then what was not clean, all of it.
	local broken = {}
	for _, name in ipairs(SCREENS) do
		if has[name] then
			for _, size in ipairs(SIZES) do
				app[size](app)
				app:open(name)
				local ok, why = pcall(function()
					app:assert_layout_clean()
				end)
				if not ok then
					table.insert(broken, name .. " on the " .. size .. ": " .. heiko.text.first_line(tostring(why)))
				end
			end
		else
			t.note("the demo has no screen `" .. name .. "` yet: skipped")
		end
	end
	t.equal(broken, {}, "the screens that do not lay out cleanly")
end)

t.screen_property("the graph lays out cleanly for any epic at any width", function(draw, app)
	local run = t.run({})
	local titles = {
		"Fix retry backoff on 429",
		"Add phone layout sweep",
		"Support custom XDG directories",
		"Compact outbox intervals eagerly",
	}
	local epic = run:tool("issue_create", { title = "The epic", type = "epic" }).issue.id
	local made = {}
	for i = 1, draw(g.integers({ min = 0, max = 8 })) do
		local blocked_by = #made > 0 and draw(g.booleans()) and { made[draw(g.integers({ min = 1, max = #made }))] } or nil
		table.insert(made, run:tool("issue_create", {
			title = draw(g.sampled_from(titles)) .. " #" .. tostring(i),
			priority = "P" .. draw(g.integers({ min = 0, max = 4 })),
			type = draw(g.sampled_from({ "bug", "feature", "task" })),
			parent = draw(g.booleans({ p = 0.8 })) and epic or nil,
			blocked_by = blocked_by,
		}).issue.id)
	end
	local view = draw(g.sampled_from({ "graph", "beads" }))
	app:resize(draw(g.integers({ min = 360, max = 1440 })), 900)
	app:render_tree(run:page("board", { view = view }))
	app:assert_layout_clean()
end, { cases = 20 })

-- A run that only investigates has no issue (ADR 0075): it opens as its
-- own page, under no issue's head, and nothing on the board or the page
-- reads Untitled, at the desktop's size and a phone's.
t.screen("a run with no issue opens as its own page, and nothing reads Untitled", function(app)
	local has = {}
	for _, screen in ipairs(app.screens()) do
		has[type(screen) == "table" and (screen.name or screen.id) or screen] = true
	end
	if not has["run-investigating"] then
		t.note("the demo has no run on no issue yet: skipped")
		return
	end
	local function untitled()
		local out = {}
		for _, el in ipairs(app:elements()) do
			if string.find(tostring(el.text or ""), "Untitled", 1, true) then
				table.insert(out, tostring(el.text))
			end
		end
		return out
	end
	for _, size in ipairs(SIZES) do
		app[size](app)
		app:open("run-investigating")
		t.equal(string.find(tostring(app:route()), "Run", 1, true) ~= nil, true, "its own page: " .. tostring(app:route()))
		t.equal(untitled(), {}, "nothing on its page reads Untitled")
		app:assert_layout_clean()
		app:open("issues-board")
		t.equal(untitled(), {}, "nothing on the board reads Untitled")
	end
end)
