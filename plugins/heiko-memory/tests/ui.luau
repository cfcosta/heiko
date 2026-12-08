-- What memory draws: the notes pages, a project's and the person's,
-- the note open with its links, what a run recalled and saved in its
-- transcript and its line in the plugin list, the review page of what
-- imports propose, the banner and menu entry that lead to it, the
-- Memories step of first-run setup, and the settings pane.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local host = require("host")
local memory = require("memory")
local note = require("note")
local read = require("import_read")
local ui_notes = require("ui_notes")
local ui_settings = require("ui_settings")

local HOME = "/home/p"
local REPO_NOTES = "/heiko/repos/shop/heiko-memory"
local USER_NOTES = "/heiko/data/heiko-memory"
local SHOP = HOME .. "/work/shop"

local ROOTS = {
	[memory.REPOSITORY] = REPO_NOTES,
	[memory.DATA] = USER_NOTES,
	["~/.claude"] = HOME .. "/.claude",
	["~/.codex"] = HOME .. "/.codex",
	["~/.gemini/antigravity"] = HOME .. "/.gemini/antigravity",
	["~/.gemini/antigravity-cli"] = HOME .. "/.gemini/antigravity-cli",
}

local function run_with(spec)
	spec = spec or {}
	spec.roots = spec.roots or ROOTS
	-- The project `the-shop`, with the one repository `shop`.
	spec.project = spec.project or "the-shop"
	spec.run_repos = spec.run_repos or { { id = "id-shop", name = "shop" } }
	spec.repos = spec.repos or { { id = "id-shop", name = "shop", folder = SHOP } }
	spec.repositories = spec.repositories or { shop = "/heiko/repos/shop" }
	spec.files = spec.files or {}
	spec.files[SHOP .. "/.keep"] = ""
	return t.run(spec)
end

-- Every piece in `piece`, itself first, depth first.
local function pieces(piece, out)
	out = out or {}
	if type(piece) ~= "table" then
		return out
	end
	if piece.piece ~= nil then
		table.insert(out, piece)
	end
	for key, value in pairs(piece) do
		if type(value) == "table" and key ~= "args" and key ~= "to" then
			pieces(value, out)
		end
	end
	return out
end

-- The note rows in `piece`: a list of notes has one for each.
local function slips(piece)
	local out = {}
	for _, each in ipairs(pieces(piece)) do
		if each.piece == "note" then
			table.insert(out, each)
		end
	end
	return out
end

-- The texts `piece` shows, of every kind.
local function texts(piece)
	local out = {}
	for _, each in ipairs(pieces(piece)) do
		for _, key in ipairs({ "text", "label", "detail", "subtitle", "title", "links", "age" }) do
			if type(each[key]) == "string" then
				table.insert(out, each[key])
			end
		end
	end
	return out
end

local function shows(piece, text)
	for _, each in ipairs(texts(piece)) do
		if string.find(each, text, 1, true) then
			return true
		end
	end
	return false
end

-- The first piece of kind `kind` in `piece` whose label or text is
-- `label`, when one is given.
local function find(piece, kind, label)
	for _, each in ipairs(pieces(piece)) do
		if each.piece == kind and (label == nil or each.label == label or each.text == label) then
			return each
		end
	end
	return nil
end

-- The switch to tick that says `label`, when one is given; every
-- switch in `piece` otherwise.
local function ticks(piece, label)
	local out = {}
	for _, each in ipairs(pieces(piece)) do
		if each.piece == "switch" then
			if label == nil then
				table.insert(out, each)
			elseif each.label == label then
				return each
			end
		end
	end
	return label == nil and out or nil
end

local function write(run, args)
	return run:tool("memory_write", args)
end

local function fact(title, extra)
	local args = { type = "fact", title = title, description = "about " .. title, body = "The " .. title .. " holds." }
	for key, value in pairs(extra or {}) do
		args[key] = value
	end
	return args
end

-- A note Claude Code saved for `folder`.
local function claude_note(files, folder, name, kind, body)
	local projects = HOME .. "/.claude/projects/" .. read.encode(folder)
	files[projects .. "/memory/" .. name .. ".md"] = "---\nname: "
		.. name
		.. "\ndescription: "
		.. name
		.. ", in short\nmetadata:\n  type: "
		.. kind
		.. "\n---\n\n"
		.. body
		.. "\n"
end

-- The import's job, ticked until no import is going.
local function settle(run)
	for _ = 1, 200 do
		run:job("import")
		local ok, text = pcall(function()
			return run.files[USER_NOTES .. "/import/checkpoint.json"]
		end)
		local checkpoint = ok and text and json.decode(text) or {}
		if checkpoint.running == nil or checkpoint.running == json.null then
			return
		end
	end
	error("the import never ended")
end

local TITLES = {
	"lanes drain in order",
	"the cache is keyed by model",
	"retries back off",
	"forks start from a turn",
	"rules are checked with decide",
}
local PATHS = { "src/a.rs", "src/b.rs", "docs/c.md" }

-- The screen lists the current notes, newest first, each with its paths
-- (what it is about and came from), its links to other notes, its
-- paragraphs, and a stale mark first when it has one.
t.property("the screen shows current notes as they are", function(draw)
	local run = run_with()
	run:call(function()
		local scope = memory.open(host.files, REPO_NOTES)
		local clock = 1000
		for _ = 1, draw(g.integers({ min = 1, max = 8 })) do
			clock += 1
			local title = draw(g.sampled_from(TITLES))
			local about = {}
			for _, p in ipairs(PATHS) do
				if draw(g.booleans()) then
					table.insert(about, p)
				end
			end
			local links = {}
			for _, p in ipairs(about) do
				table.insert(links, { to = p, type = "about" })
			end
			if draw(g.booleans()) then
				table.insert(links, { to = note.slug(draw(g.sampled_from(TITLES))), type = "refines", why = draw(g.sampled_from({ "", "it says more" })) ~= "" and "it says more" or nil })
			end
			local files = {}
			if draw(g.booleans()) then
				table.insert(files, draw(g.sampled_from(PATHS)))
			end
			local paragraphs = {}
			for _ = 1, draw(g.integers({ min = 1, max = 3 })) do
				table.insert(paragraphs, draw(g.sampled_from({ "One line.", "Two\nlines.", "See [[" .. note.slug(TITLES[1]) .. "]]." })))
			end
			local draft = {
				type = draw(g.sampled_from({ "fact", "gotcha", "decision" })),
				title = title,
				description = "about " .. title,
				body = table.concat(paragraphs, "\n\n"),
				tags = {},
				links = links,
				source = { by = "agent", files = files },
			}
			local existing = scope.notes:ids()
			if #existing > 0 and draw(g.booleans()) then
				draft.supersedes = draw(g.sampled_from(existing))
			end
			-- A title taken without a target is refused; that is fine here.
			scope:write(draft, clock)
			if draw(g.booleans()) then
				clock += 1
				scope:mark_stale({ draw(g.sampled_from(PATHS)) }, "it changed", clock, clock)
			end
		end
		local book = ui_notes.notebook(scope.notes, clock)
		local current = {}
		for _, n in ipairs(scope.notes:list()) do
			if not note.is_superseded(n) then
				table.insert(current, n)
			end
		end
		table.sort(current, function(a, b)
			if a.updated ~= b.updated then
				return a.updated > b.updated
			end
			return a.id < b.id
		end)
		t.equal(#book, #current)
		for i, entry in ipairs(book) do
			local n = current[i]
			t.equal(entry.id, n.id)
			local paths, seen = {}, {}
			for _, link in ipairs(n.links) do
				if link.type == "about" and not seen[link.to] then
					seen[link.to] = true
					table.insert(paths, link.to)
				end
			end
			for _, file in ipairs(n.source.files) do
				if not seen[file] then
					seen[file] = true
					table.insert(paths, file)
				end
			end
			table.sort(paths)
			t.equal(entry.paths, paths)
			-- Links to notes, listed or bare in the body, with why, or their
			-- type when no reason was given; paths are not links.
			local links = {}
			for _, link in ipairs(note.all_links(n)) do
				if link.type ~= "about" then
					table.insert(links, { to = link.to, why = link.why or (string.gsub(link.type, "_", " ")) })
				end
			end
			t.equal(entry.links, links)
			for _, link in ipairs(entry.links) do
				t.equal(not table.find(PATHS, link.to), true, "a path is no link")
			end
			t.equal(string.sub(entry.body[1] or "", 1, #"May be stale") == "May be stale", n.stale ~= nil)
			-- The stale mark, then the description, then the body's
			-- paragraphs, one line each.
			local count = 0
			for _ in string.gmatch(n.body .. "\n\n", "(.-)\n\n") do
				count += 1
			end
			t.equal(#entry.body, (n.stale and 1 or 0) + 1 + count)
			for _, p in ipairs(entry.body) do
				t.equal(not string.find(p, "\n", 1, true), true, p)
			end
		end
	end)
end)

-- `ago` names the largest whole unit the time since fits, and never runs
-- backwards as more time passes.
t.property("ago names the largest whole unit", function(draw)
	local then_ = draw(g.integers({ min = 0, max = 2 ^ 40 }))
	local a = draw(g.integers({ min = 0, max = 2 ^ 36 }))
	local b = draw(g.integers({ min = 0, max = 2 ^ 36 }))
	local short, long = math.min(a, b), math.max(a, b)
	-- Each unit, in seconds, and the next unit's size: the count stays
	-- below it, but for years.
	local UNITS = {
		{ "minute", 60, 60 },
		{ "hour", 3600, 24 },
		{ "day", 86400, 30 },
		{ "month", 2592000, 13 },
		{ "year", 31536000, math.huge },
	}
	local function rank(elapsed_ms)
		local said = ui_notes.ago(then_ + elapsed_ms, then_)
		local elapsed = elapsed_ms // 1000
		if said == "just now" then
			t.equal(elapsed < 60, true, said)
			return 0, 0
		end
		local count, word = string.match(said, "^(%d+) (%a+) ago$")
		t.equal(count ~= nil, true, said)
		count = tonumber(count)
		local unit = string.gsub(word, "s$", "")
		local at = nil
		for i, each in ipairs(UNITS) do
			if each[1] == unit then
				at = i
			end
		end
		t.equal(at ~= nil, true, said)
		local seconds, next = UNITS[at][2], UNITS[at][3]
		t.equal(count * seconds <= elapsed and elapsed < (count + 1) * seconds, true, said)
		t.equal(count >= 1 and count < next, true, said)
		t.equal(string.sub(word, -1) == "s", count ~= 1, said)
		return at, count
	end
	local r1, c1 = rank(short)
	local r2, c2 = rank(long)
	t.equal(r1 < r2 or (r1 == r2 and c1 <= c2), true, "it runs backwards")
	t.equal(ui_notes.ago(then_, then_ + long), "just now", "a future time is now")
end)

t.case("ago turns at each unit's start", function()
	local cases = {
		{ 59999, "just now" },
		{ 60000, "1 minute ago" },
		{ 3599999, "59 minutes ago" },
		{ 3600000, "1 hour ago" },
		{ 86399999, "23 hours ago" },
		{ 86400000, "1 day ago" },
		{ 2592000000, "1 month ago" },
		{ 31535999999, "12 months ago" },
		{ 31536000000, "1 year ago" },
		{ 63072000000, "2 years ago" },
	}
	for _, each in ipairs(cases) do
		t.equal(ui_notes.ago(5 + each[1], 5), each[2], tostring(each[1]))
	end
end)

-- What memory's view makes of its log: a note for each recall, save and
-- failure, in order, a stale mark none; and its line from the notes the
-- repository had as the run started.
t.property("the view notes what memory did", function(draw)
	local kinds = draw(g.lists(g.integers({ min = 0, max = 3 }), { max = 8 }))
	local log, expected = {}, {}
	for n, kind in ipairs(kinds) do
		if kind == 0 then
			table.insert(log, { kind = "marked", notes = { "a" }, why = "it changed" })
		elseif kind == 1 then
			table.insert(log, { kind = "recalled", notes = { { id = "n-1", title = "a" } } })
			table.insert(expected, "Recalled 1 note")
		elseif kind == 2 then
			local calls = {}
			for _ = 1, n do
				table.insert(calls, { tool = "memory_write" })
			end
			table.insert(log, { kind = "saved", calls = calls })
			table.insert(expected, n == 1 and "Saved 1 note" or ("Saved " .. n .. " notes"))
		else
			table.insert(log, { kind = "error", message = "offline" })
			table.insert(expected, "offline")
		end
	end
	local notes = draw(g.optional(g.integers({ min = 0, max = 3 })))
	local run = run_with({ state = { log = log, notes = notes } })
	local view = run:view()
	local said = {}
	for i = 0, #expected - 1 do
		local mark = view.notes["m" .. i]
		t.equal(mark ~= nil, true, "mark m" .. i)
		table.insert(said, mark.text)
	end
	t.equal(view.notes["m" .. #expected], nil)
	t.equal(said, expected)
	t.equal(view.status ~= nil, notes ~= nil)
	if notes ~= nil then
		local want = notes == 0 and "no notes yet" or notes == 1 and "1 note" or (notes .. " notes")
		t.equal(view.status.text, want)
	end
end)

t.case("a recalled note and a saved one are links to their notes", function()
	local run = run_with({
		state = {
			log = { { kind = "recalled", notes = { { id = "retry", title = "Retries" }, { id = "user:terse", title = "Terse" } } } },
		},
	})
	-- A line of words (ADR 0073); its notes are under it, once opened.
	local note = run:view().notes.m0
	t.equal(note.text, "Recalled 2 notes")
	local mark = note.body
	-- Each opens its note: the project's on its page, the person's
	-- on theirs.
	local retries, terse = find(mark, "link", "Retries").to, find(mark, "link", "Terse").to
	t.equal(retries.page, "notes")
	t.equal(retries.params, { note = "retry", project = "the-shop" })
	t.equal(terse.page, "notes")
	t.equal(terse.params, { note = "terse" })

	local saving = run_with({
		state = { log = { { kind = "saved", calls = { { tool = "memory_write", details = { id = "retry", title = "Retries" } } } } } },
	})
	t.equal(saving:view().notes.m0.text, "Saved 1 note")
	local saved = find(saving:view().notes.m0.body, "link", "Retries")
	t.equal(saved.to.params, { note = "retry", project = "the-shop" })
end)

t.case("a run starts with how many notes its project has", function()
	local run = run_with()
	write(run, fact("one"))
	write(run, fact("two"))
	run:start({ input = "nothing", model = "m" })
	t.equal(run:view().status.text, "2 notes")
end)

t.case("a project's notes page lists, filters, searches and opens its notes", function()
	local run = run_with()
	write(run, fact("lanes drain", { links = { { to = "src/lane.rs", type = "about" } } }))
	write(run, fact("cache keys", { type = "gotcha", links = { { to = "lanes-drain", type = "refines", why = "it says when" } } }))
	local page = run:page("notes", {})
	-- A tab for every note, then one for each kind there is, each with
	-- its count.
	local function tab(tree, label)
		for _, each in ipairs(find(tree, "tabs").tabs) do
			if each.label == label then
				return each
			end
		end
		return nil
	end
	t.equal(#slips(tab(page, "All")), 2)
	t.equal(find(page, "header").title, "Memory")
	t.equal(find(page, "header").meta, {})
	t.equal(tab(page, "All").badge, "2")
	t.equal(tab(page, "Facts").badge, "1")
	t.equal(#slips(tab(page, "Gotchas")), 1)
	t.equal(tab(page, "Decisions"), nil, "a kind with no notes has no tab")
	t.equal(find(page, "search").id, "search")
	-- No tool on this computer: no way to import.
	t.equal(find(page, "button", "Import"), nil)

	-- Each row opens its note, and a link out and a backlink both count;
	-- a note nothing links says nothing.
	for _, slip in ipairs(slips(page)) do
		t.equal(slip.to.page, "notes")
	end
	t.equal(shows(page, "1 link"), true)
	t.equal(shows(page, "no links"), false)

	local searched = run:page("notes", { drafts = { search = "LANES" } })
	t.equal(#slips(tab(searched, "All")), 1)
	t.equal(shows(searched, "lanes drain"), true, "the note that matches")
	local none = run:page("notes", { drafts = { search = "nothing like it" } })
	t.equal(find(none, "empty").text, "No notes match.")

	local open = run:page("notes", { note = "lanes-drain" })
	local back = find(open, "button", "All notes")
	t.equal(back ~= nil, true, "back to all notes button")
	t.equal(back.action, "heiko.open")
	t.equal(back.icon, "back")
	t.equal(find(open, "title").text, "lanes drain")
	t.equal(find(open, "title").subtitle, "about lanes drain")
	t.equal(find(open, "pill", "fact") ~= nil, true, "kind pill")
	t.equal(shows(open, "by the agent"), true, "who wrote it")
	t.equal(shows(open, "test"), true, "model")
	t.equal(shows(open, "edited just now"), true, "when it was edited")
	t.equal(shows(open, "lanes-drain"), true, "quiet slug")
	t.equal(find(open, "pill", "src/lane.rs") ~= nil, true, "file path pill")
	t.equal(shows(open, "Links out"), false, "no empty links out section")
	t.equal(shows(open, "Backlinks · 1"), true, "its backlink")
	t.equal(shows(open, "it says when"), true, "why it links")
	local graph = find(open, "graph")
	t.equal(#graph.nodes, 2)
	t.equal(graph.nodes[2].to.params, { note = "cache-keys" })

	write(run, fact("isolated note"))
	local alone = run:page("notes", { note = "isolated-note" })
	t.equal(find(alone, "graph"), nil, "no empty neighborhood graph without links")
	t.equal(shows(alone, "Neighborhood"), false, "no neighborhood heading without links")
	t.equal(shows(alone, "Links out"), false, "no links out heading without links")
	t.equal(shows(alone, "Backlinks"), false, "no backlinks heading without links")
	t.equal(shows(alone, "No linked notes yet."), true, "quiet empty-links notice")

	local empty = run_with():page("notes", {})
	t.equal(find(empty, "empty").text, "No notes yet.")
end)

t.case("the person's notes are a page of the app, and its sidebar entry counts them", function()
	local run = run_with()
	write(run, fact("terse answers", { type = "preference", scope = "user" }))
	local page = run:app_page_of("notes", {})
	t.equal(find(page, "header").title, "Your notes")
	t.equal(#slips(find(page, "tabs").tabs[1]), 1)
	t.equal(run:app().nav.detail, "1 note")
	t.equal(run:project_data().nav.detail, "0 notes")
end)

t.case("an imported note says where it came from", function()
	local files = {}
	claude_note(files, SHOP, "make-check", "project", "Run `make check`.")
	local run = run_with({ files = files })
	run:job("import")
	run:action("import", { request = { parts = { claude_saved = true, claude_chats = false, codex_saved = false, codex_chats = false } } })
	settle(run)
	local review = run:app_page_of("import", {})
	local ids = {}
	for _, each in ipairs(ticks(review)) do
		if each.args.act and each.args.act.act == "tick" then
			table.insert(ids, each.args.act.id)
		end
	end
	t.equal(#ids, 1)
	run:action("act", { act = { act = "keep", ids = ids } })
	local page = run:page("notes", { note = "make-check" })
	t.equal(find(page, "pill", "fact") ~= nil, true, "kind pill")
	t.equal(shows(page, "from Claude Code"), true, "from Claude Code")
	t.equal(shows(run:app_page_of("import", {}), "Kept 1 note."), true, "what keeping did")
end)

t.case("the review page shows what waits, by tab, and keeps what is ticked", function()
	local files = {}
	claude_note(files, SHOP, "make-check", "project", "Run `make check`.")
	claude_note(files, SHOP, "terse", "feedback", "The person wants terse replies.")
	local run = run_with({ files = files })
	local before = run:app_page_of("import", {})
	t.equal(find(before, "title").text, "No notes to keep")
	run:job("import")
	t.equal(
		shows(run:app_page_of("import", {}), "Nothing waits. Import to read what Claude Code, Codex and Antigravity kept."),
		true,
		"nothing yet"
	)
	run:action("import", { request = {} })
	t.equal(run.interfaces[#run.interfaces], { action = "open", args = { page = "import" } })
	settle(run)
	local page = run:app_page_of("import", {})
	t.equal(find(page, "title").text, "2 notes to keep")
	t.equal(find(page, "title").subtitle, "From 2 Claude Code notes.")
	t.equal(find(page, "pill").text, "All 2")
	t.equal(find(page, "link", "About you 1") ~= nil, true, "the person's tab")
	t.equal(find(page, "link", "shop 1") ~= nil, true, "the repository's tab")
	t.equal(find(page, "link", "Need a look 0"), nil)
	t.equal(shows(page, "About you · 1 · saved for every project"), true, "the person's section")
	t.equal(shows(page, "2 to keep · 0 left for you to decide"), true, "both ticked")
	local yours = run:app_page_of("import", { repo = "you" })
	t.equal(find(yours, "pill").text, "About you 1")
	local searched = run:app_page_of("import", { drafts = { ["review-search"] = "TERSE" } })
	t.equal(shows(searched, "1 to keep · 0 left for you to decide"), true, "one matches")

	-- Unticking one keeps the other alone.
	local tick = ticks(page, "make-check")
	t.equal(tick ~= nil, true, "a tick per proposal")
	t.equal(tick.on, true, "kept until unticked")
	run:action(tick.action, tick.args)
	local after = run:app_page_of("import", {})
	t.equal(shows(after, "1 to keep · 1 left for you to decide"), true, "one unticked")
	local keep = find(after, "button", "Keep 1 note")
	t.equal(keep.kind, "primary")
	run:action(keep.action, keep.args)
	local kept = run:app_page_of("import", {})
	t.equal(shows(kept, "Kept 1 note."), true, "what keeping did")
	t.equal(find(kept, "title").text, "1 note to keep")
	-- Keeping none drops what is in view.
	local drop = find(kept, "button", "Keep none")
	run:action(drop.action, drop.args)
	t.equal(find(run:app_page_of("import", {}), "title").text, "No notes to keep")
	-- With nothing ticked, the keep button asks for nothing.
	t.equal(run:action("act", {}), nil)
end)

t.case("a banner on a project's notes leads to what its repository's tools kept", function()
	local files = {}
	claude_note(files, SHOP, "make-check", "project", "Run `make check`.")
	local run = run_with({ files = files })
	run:job("import")
	local page = run:page("notes", {})
	t.equal(shows(page, "Other agents know this repository"), true, "the banner")
	t.equal(shows(page, "Claude Code kept 1 note for ~/work/shop."), true, "what they kept")
	local bring = find(page, "button", "Bring what they kept")
	t.equal(bring.kind, "primary")
	t.equal(find(page, "button", "Import") ~= nil, true, "the way to import")
	run:action(bring.action, bring.args)
	t.equal(run.interfaces[#run.interfaces].action, "open")
	settle(run)
	local ready = run:page("notes", {})
	t.equal(shows(ready, "1 note is ready to look at."), true, "ready")
	local review = find(ready, "button", "Review 1 note")
	t.equal(review.action, "heiko.open")
	t.equal(review.args, { page = "import", params = { repo = "shop" } })
	t.equal(find(ready, "button", "Read its 1 chat too"), nil, "no chat to read")
	run:action("act", find(ready, "button", "Not now").args)
	t.equal(not shows(run:page("notes", {}), "know this repository"), true, "not now hides it")
	-- In the project's menu, the way to import.
	t.equal(find(run:app().menu, "button", "Import from other agents…") ~= nil, true, "the menu's entry")
end)

t.case("a banner is on the notes of the project its repository is in, and no other's", function()
	local files = {}
	claude_note(files, SHOP, "make-check", "project", "Run `make check`.")
	local repos = {
		{ id = "id-shop", name = "shop", folder = SHOP, project = "the-shop" },
		{ id = "id-site", name = "site", folder = HOME .. "/work/site", project = "the-site" },
		{ id = "id-tools", name = "tools", folder = HOME .. "/work/tools", project = "the-shop" },
	}
	-- From the shop's other repository too: the banner is the project's.
	local shop = run_with({ files = files, repos = repos, run_repos = { { name = "tools" }, { name = "shop" } } })
	shop:job("import")
	t.equal(shows(shop:page("notes", {}), "Claude Code kept 1 note for ~/work/shop."), true, "the project's banner")
	t.equal(shop:project_data().banners[1].repository, "shop")
	local site = run_with({ files = files, repos = repos, project = "the-site", run_repos = { { name = "site" } } })
	t.equal(shows(site:page("notes", {}), "know this repository"), false, "another project's page")
	t.equal(site:project_data().banners, nil)
end)

t.case("a banner offers to read the repository's chats too, once notes are ready", function()
	local files = {}
	claude_note(files, SHOP, "make-check", "project", "Run `make check`.")
	local projects = HOME .. "/.claude/projects/" .. read.encode(SHOP)
	files[projects .. "/s1.jsonl"] = json.encode({
		type = "user",
		cwd = SHOP,
		timestamp = "2026-10-04T10:00:00Z",
		message = { role = "user", content = "Always run make check." },
	}) .. "\n"
	local run = run_with({ files = files })
	run:job("import")
	-- Nothing is ready yet: the banner brings what they kept, chats too.
	local before = run:page("notes", {})
	t.equal(find(before, "button", "Bring what they kept") ~= nil, true, "the way to bring them")
	t.equal(find(before, "button", "Read its 1 chat too"), nil, "no chats offered before notes are ready")
	run:action("import", { request = { parts = { claude_saved = true, claude_chats = false, codex_saved = false, codex_chats = false } } })
	settle(run)
	local page = run:page("notes", {})
	t.equal(find(page, "button", "Review 1 note") ~= nil, true, "ready")
	local chats = find(page, "button", "Read its 1 chat too")
	t.equal(chats ~= nil, true, "the chat to read")
	t.equal(chats.args.act.act, "import")
end)

t.case("the setup step shows each tool found and where its folders go", function()
	local none = run_with()
	none:job("import")
	t.equal(none:setup(none:app(), {}), nil, "no step without a tool")

	local files = {}
	claude_note(files, SHOP, "make-check", "project", "Run `make check`.")
	claude_note(files, SHOP, "terse", "user", "The person wants terse replies.")
	claude_note(files, HOME .. "/work/other", "lint", "project", "Lint first.")
	files[HOME .. "/work/other/.keep"] = ""
	local run = run_with({ files = files })
	run:job("import")
	local app = run:app()
	-- A picked repository no folder of the tool's is in shows no row.
	local step = run:setup(app, { { name = "acme/shop", folder = SHOP }, { name = "acme/none", folder = HOME .. "/work/none" } })
	t.equal(#find(step.body, "table").rows, 3)
	t.equal(step.title, "Memories")
	t.equal(step.at, "after_repositories")
	t.equal(step.heading, "Bring what your other agents learned")
	t.equal(string.find(step.detail, "^Claude Code is on this computer%.") ~= nil, true, step.detail)
	local body = step.body
	t.equal(find(body, "heading").text, "Claude Code")
	t.equal(shows(body, "Its memory · 3 notes"), true, "what it saved")
	t.equal(shows(body, "shop · 1 note"), true, "where the shop folder goes")
	t.equal(shows(body, "About you · 1 note"), true, "what is about the person")
	t.equal(shows(body, "1 other folder"), true, "the folder heiko does not have")
	t.equal(shows(body, "left out"), true, "left out, unless asked")
	local others = ticks(body, "Also bring folders heiko does not have yet, to use when you add them")
	t.equal(others.on, false)
	run:action(others.action, others.args)
	local chosen = run:setup(run:app(), { { name = "acme/shop", folder = SHOP } })
	t.equal(shows(chosen.body, "kept for when you add them"), true, "kept for later")
	local go = find(chosen.body, "button", "Read and show me the notes")
	t.equal(go.kind, "primary")
	t.equal(go.args.request.others, true)
	t.equal(go.args.request.only, { { folder = SHOP } })
	run:action(go.action, go.args)
	t.equal(run.interfaces[#run.interfaces], { action = "setup_done", args = {} })
	local checkpoint = json.decode(run.files[USER_NOTES .. "/import/checkpoint.json"])
	t.equal(checkpoint.running ~= nil and checkpoint.running ~= json.null, true, "the import started")
end)

t.case("setup_start honors setup.json even when clicked with a stale button request", function()
	local files = {}
	claude_note(files, SHOP, "rule", "project", "Rule body.")
	claude_note(files, HOME .. "/work/other", "other", "project", "Other body.")
	files[HOME .. "/work/other/.keep"] = ""
	local run = run_with({ files = files })
	run:job("import")
	local step = run:setup(run:app(), { { name = "acme/shop", folder = SHOP } })
	-- Grab the button BEFORE toggling `others = true` (simulating a click
	-- before the setup tree re-renders).
	local stale_go = find(step.body, "button", "Read and show me the notes")
	t.equal(stale_go.args.request.others, false)
	local others = ticks(step.body, "Also bring folders heiko does not have yet, to use when you add them")
	run:action(others.action, others.args)
	run:action(stale_go.action, stale_go.args)
	local checkpoint = json.decode(run.files[USER_NOTES .. "/import/checkpoint.json"])
	t.equal(checkpoint.running.others, true, "persisted setup.json others=true wins over stale button args")
	t.equal(checkpoint.running.only, { { folder = SHOP } }, "picked repo filter is preserved")
end)

t.case("Antigravity appears in banners, setup cards, and note metadata", function()
	local ag = HOME .. "/.gemini/antigravity-cli"
	local files = {
		[ag .. "/history.jsonl"] = json.encode({
			conversationId = "ag-ui",
			workspace = SHOP,
			timestamp = 1764500000000,
		}) .. "\n",
		[ag .. "/brain/ag-ui/walkthrough.md"] = "# Walkthrough\n\nDetails.\n",
		[ag .. "/brain/ag-ui/.system_generated/logs/transcript.jsonl"] = json.encode({
			type = "USER_INPUT",
			content = "Check build.",
			created_at = "2026-12-02T10:00:00Z",
		}) .. "\n",
	}
	local run = run_with({ files = files })
	run:job("import")
	local page = run:page("notes", {})
	t.equal(shows(page, "Other agents know this repository"), true, "banner heading")
	t.equal(shows(page, "Antigravity kept 1 artifact for ~/work/shop."), true, "banner body")

	local step = run:setup(run:app(), { { name = "acme/shop", folder = SHOP } })
	t.equal(step ~= nil, true, "setup step shown for Antigravity")
	t.equal(string.find(step.detail, "^Antigravity is on this computer%.") ~= nil, true, step.detail)
	t.equal(shows(step.body, "Antigravity"), true, "card heading")
	t.equal(shows(step.body, "~/.gemini/antigravity"), true, "card path")
	t.equal(shows(step.body, "Its artifacts · 1 artifact"), true, "artifacts switch")
	t.equal(shows(step.body, "Its chats · 1 conversation"), true, "chats switch")
	t.equal(shows(step.body, "shop · 1 artifact"), true, "folder mapping")

	local entry = ui_notes.entry({
		id = "ag-note",
		type = "fact",
		title = "From AG",
		description = "Short",
		body = "Body.",
		updated = 1000,
		source = { by = "inferred", imported = { from = "antigravity", path = "~/.gemini/antigravity-cli/brain/ag-ui/walkthrough.md" } },
	}, 2000)
	t.equal(entry.by, "from Antigravity")
end)

t.case("the settings pane binds its settings and says what memory runs as", function()
	local models = { { id = "gpt-6-luna", family = "luna", efforts = { "low", "medium" } } }
	local pane = run_with({ models = models }):settings_view({ family = "luna", reasoning = "low", follow_chat = false, after_each_run = true })
	t.equal(find(pane, "toggle").key, "after_each_run")
	t.equal(find(pane, "choice").options, ui_settings.FAMILIES)
	t.equal(find(pane, "mono").text, "Runs as gpt-6-luna · low.")
	local settings = { family = "luna", reasoning = "high", follow_chat = false, after_each_run = true }
	t.equal(ui_settings.runs_as(settings, models), "Runs as gpt-6-luna · auto.")
	settings.reasoning = "auto"
	t.equal(ui_settings.runs_as(settings, models), "Runs as gpt-6-luna · auto.")
	settings.family = "sol"
	t.equal(ui_settings.runs_as(settings, models), "No sol model on the plan: runs as each chat's model.")
	settings.follow_chat = true
	t.equal(ui_settings.runs_as(settings, models), "Runs as each chat's model.")
end)

-- The board's page (`memory.html`): the search beside a tab for each
-- kind, and a row a note, on the desktop and a phone.
t.screen("the notes page lays out cleanly on the desktop and a phone", function(app)
	local run = run_with()
	write(run, fact("429 vs 503 in the Responses API"))
	write(run, fact("Spread reconnects with jitter", { type = "decision" }))
	write(run, fact("Rotation must drain lanes first", { type = "gotcha", links = { { to = "spread-reconnects-with-jitter", type = "refines", why = "it says when" } } }))
	write(run, fact("Tests use the fake OpenAI server", { type = "convention" }))
	local page = run:page("notes", {})
	for _, size in ipairs({ "desktop", "phone" }) do
		app[size](app)
		app:render_tree(page)
		app:assert_layout_clean()
		app:assert_visible("All")
		app:assert_visible("Gotchas")
	end
end)

-- A note detail page lays out cleanly both when it has linked neighbors
-- (showing its reading card, neighborhood map, and link lists) and when
-- it is isolated (omitting the empty graph canvas).
t.screen("the note detail page lays out cleanly on desktop and phone", function(app)
	local run = run_with()
	write(run, fact("Spread reconnects with jitter", { type = "decision" }))
	write(run, fact("Rotation must drain lanes first", {
		type = "gotcha",
		links = {
			{ to = "crates/heiko-ai/src/ws/proto/pool.rs", type = "about" },
			{ to = "spread-reconnects-with-jitter", type = "refines", why = "jitter moves the deadline" },
		},
	}))
	write(run, fact("Standalone note without links", { type = "fact" }))
	local linked = run:page("notes", { note = "rotation-must-drain-lanes-first" })
	local alone = run:page("notes", { note = "standalone-note-without-links" })
	for _, size in ipairs({ "desktop", "phone" }) do
		app[size](app)
		app:render_tree(linked)
		app:assert_layout_clean()
		app:assert_visible("All notes")
		app:assert_visible("Rotation must drain lanes first")
		app:assert_visible("Neighborhood")
		app:render_tree(alone)
		app:assert_layout_clean()
		app:assert_visible("Standalone note without links")
		app:assert_visible("No linked notes yet.")
	end
end)

-- Recalled and saved notes in the run transcript align cleanly on the spine
-- on both desktop and phone, collapsed and expanded.
t.screen("recalled and saved notes lay out cleanly in the run transcript", function(app)
	local recalled = ui_notes.mark({
		kind = "recalled",
		notes = { { id = "retries", title = "Retries" } },
	}, "heiko-agent", function(id)
		return id
	end)
	local saved = ui_notes.mark({
		kind = "saved",
		calls = { { details = { id = "jitter", title = "Spread reconnects with jitter" } } },
	}, "heiko-agent", function(id)
		return id
	end)

	app:open("run")
	app:run_event({
		PluginReport = {
			run = "retry-after",
			plugin = "heiko-luau-plugins",
			body = {
				kind = "view",
				plugin = "heiko-memory",
				view = { notes = { m0 = recalled } },
			},
		},
	})
	app:run_event({
		ToolStart = {
			run = "retry-after",
			call_id = "mem-spine-check",
			tool = "read",
			args = { path = "src/lib.rs" },
		},
	})
	app:run_event({
		PluginReport = {
			run = "retry-after",
			plugin = "heiko-luau-plugins",
			body = {
				kind = "view",
				plugin = "heiko-memory",
				view = { notes = { m0 = recalled, m1 = saved } },
			},
		},
	})

	for _, size in ipairs({ "desktop", "phone" }) do
		app[size](app)
		app:assert_text("Recalled 1 note")
		app:assert_text("Saved 1 note")
		app:assert_layout_clean()

		-- Both memory rows share the same spine-aligned x-offset as tool steps.
		local elements = app:elements()
		local tool_x, memory_x, recalled_x, saved_x
		for _, el in ipairs(elements) do
			if el.text == "read" then
				tool_x = el.x
			elseif el.text == "memory" and memory_x == nil then
				memory_x = el.x
			elseif el.text == "Recalled 1 note" then
				recalled_x = el.x
			elseif el.text == "Saved 1 note" then
				saved_x = el.x
			end
		end
		t.equal(tool_x ~= nil, true, "tool verb found on " .. size)
		t.equal(memory_x, tool_x, "memory verb aligns with tool verb on " .. size)
		t.equal(recalled_x ~= nil, true, "recalled subject found on " .. size)
		t.equal(saved_x ~= nil, true, "saved subject found on " .. size)
		t.equal(recalled_x > tool_x, true, "recalled subject sits right of spine verb on " .. size)
		t.equal(saved_x > tool_x, true, "saved subject sits right of spine verb on " .. size)

		-- Expanding a memory note reveals its indented link cleanly, then collapses again.
		app:click("Recalled 1 note")
		app:assert_text("Retries")
		app:assert_layout_clean()
		app:click("Recalled 1 note")
		app:assert_layout_clean()
	end
end)
