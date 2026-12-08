-- Memory's items in a project's inbox (ADR 0075): the notes Claude Code
-- and Codex kept for one of its repositories, once an import has them
-- ready to look at, are one item of that repository, until the person
-- keeps them, drops them or leaves them for later. Notes alone, and an
-- import with nothing ready, wait on no one.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local memory = require("memory")
local read = require("import_read")
local ui_import = require("ui_import")

local HOME = "/home/p"
local USER_NOTES = "/heiko/data/heiko-memory"
local FOLDERS = { shop = HOME .. "/work/shop", tools = HOME .. "/work/tools", site = HOME .. "/work/site" }
local NAMES = { "shop", "tools", "site" }

local ROOTS = {
	[memory.REPOSITORY] = "/heiko/repos/shop/heiko-memory",
	[memory.DATA] = USER_NOTES,
	["~/.claude"] = HOME .. "/.claude",
	["~/.codex"] = HOME .. "/.codex",
	["~/.gemini/antigravity"] = HOME .. "/.gemini/antigravity",
	["~/.gemini/antigravity-cli"] = HOME .. "/.gemini/antigravity-cli",
}

-- Heiko's repositories: shop and tools are the project `the-shop`'s,
-- site another's.
local REPOS = {
	{ id = "id-shop", name = "shop", folder = FOLDERS.shop, project = "the-shop" },
	{ id = "id-tools", name = "tools", folder = FOLDERS.tools, project = "the-shop" },
	{ id = "id-site", name = "site", folder = FOLDERS.site, project = "the-site" },
}

-- A run of `the-shop` on `files`.
local function run_on(files)
	for _, folder in pairs(FOLDERS) do
		files[folder .. "/.keep"] = ""
	end
	return t.run({
		now = "2026-11-05T09:00:00Z",
		roots = ROOTS,
		project = "the-shop",
		run_repos = { { id = "id-shop", name = "shop" }, { id = "id-tools", name = "tools" } },
		repos = REPOS,
		repositories = { shop = "/heiko/repos/shop", tools = "/heiko/repos/tools", site = "/heiko/repos/site" },
		files = files,
	})
end

-- A note Claude Code saved for `folder`.
local function claude_note(files, folder, name, body)
	local projects = HOME .. "/.claude/projects/" .. read.encode(folder)
	files[projects .. "/memory/" .. name .. ".md"] = "---\nname: "
		.. name
		.. "\ndescription: "
		.. name
		.. ", in short\nmetadata:\n  type: project\n---\n\n"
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

-- A world: the run, its clock, and how many notes the tools kept.
local function world()
	local w = { files = {}, n = 0, seconds = 0 }
	w.run = run_on(w.files)
	return w
end

-- Later, past the next look at the tools.
local function later(w)
	w.seconds += 61
	w.run:at(rfc3339.format(rfc3339.parse("2026-11-05T09:00:00Z") + w.seconds))
end

local function imports_now(w)
	later(w)
	w.run:job("import")
	w.run:action("import", { request = {} })
	settle(w.run)
end

local function items_of(w)
	return w.run:project_data().inbox or {}
end

-- The proposals ready for `repo`, and how many are ticked.
local function ready_for(w, repo)
	local ready, ticked = {}, 0
	for _, pending in ipairs(w.run:app().imports.pending) do
		if pending.repo == repo then
			table.insert(ready, pending)
			if pending.keep then
				ticked += 1
			end
		end
	end
	return ready, ticked
end

-- The items, held to what the import says.
local function check_items(w)
	local imports = w.run:app().imports
	local items = items_of(w)
	local by = {}
	for _, item in ipairs(items) do
		t.equal(by[item.id], nil, "an id is one item's")
		by[item.id] = item
	end
	local want = 0
	for _, repo in ipairs({ "shop", "tools" }) do
		local ready, ticked = ready_for(w, repo)
		local item = by["import:" .. repo]
		if imports.banners[repo] ~= nil and #ready > 0 then
			want += 1
			t.equal(item ~= nil, true, repo .. " has notes ready, and its item")
			t.equal({ item.icon, item.title }, { "memory", "Memory" })
			t.equal(item.line, heiko.count.plural(#ready, "note is", "notes are") .. " ready to look at in " .. repo)
			t.equal(item.run, nil)
			t.equal(item.open, { label = "Review " .. heiko.count.plural(#ready, "note"), page = "import", params = { repo = repo } })
			local last = item.actions[#item.actions]
			t.equal(last, { label = "Not now", action = "act", args = { act = { act = "not_now", repo = repo } }, said = "You left them for later" })
			if ticked > 0 then
				t.equal(#item.actions, 2)
				t.equal(item.actions[1], {
					label = "Keep " .. heiko.count.plural(ticked, "note"),
					action = "import_keep",
					args = { repo = repo },
					primary = true,
					said = "You kept " .. heiko.count.plural(ticked, "note"),
				})
			else
				t.equal(#item.actions, 1, "nothing ticked, nothing to keep")
			end
			for _, pending in ipairs(ready) do
				t.equal(t.ui.has_text(item.detail, pending.title), true, "it shows " .. pending.title)
			end
		else
			t.equal(item, nil, repo .. " has nothing ready, and no item")
		end
	end
	t.equal(#items, want, "one item a repository with notes ready")
	-- Another project's repository never shows here.
	t.equal(by["import:site"], nil)
end

t.machine("notes ready to look at are their repository's one item until answered", {
	init = world,
	steps = 12,
	rules = {
		-- A tool keeps a note for a repository: nothing waits until an
		-- import reads it.
		a_tool_keeps = {
			weight = 2,
			run = function(w, draw)
				w.n += 1
				local repo = draw(g.sampled_from(NAMES))
				local before = json.encode(items_of(w))
				claude_note(w.files, FOLDERS[repo], "note-" .. w.n, "The note " .. w.n .. " of " .. repo .. " holds.")
				t.equal(json.encode(items_of(w)), before, "a note not yet read changes no item")
			end,
		},
		imports = {
			weight = 2,
			run = function(w)
				imports_now(w)
			end,
		},
		unticks = function(w, draw)
			local pending = w.run:app().imports.pending
			t.assume(#pending > 0)
			local one = draw(g.sampled_from(pending))
			w.run:action("act", { act = { act = "tick", id = one.id, keep = not one.keep } })
		end,
		-- An answer on the card: the item is gone, whichever it was.
		answers = {
			weight = 3,
			run = function(w, draw)
				local items = items_of(w)
				t.assume(#items > 0)
				local item = draw(g.sampled_from(items))
				local action = draw(g.sampled_from(item.actions))
				local repo = item.open.params.repo
				local ready, ticked = ready_for(w, repo)
				local others = {}
				for _, other in ipairs(items) do
					if other.id ~= item.id then
						table.insert(others, other)
					end
				end
				w.run:action(action.action, action.args)
				t.equal(items_of(w), others, "answered, it waits no more, and the others wait on")
				local left = ready_for(w, repo)
				if action.action == "import_keep" then
					t.equal(#left, #ready - ticked, "the ticked are kept, the rest is the review page's")
				else
					t.equal(#left, #ready, "left for later, nothing is dropped")
				end
			end,
		},
		-- Decided on the review page: with none left, the item is gone.
		keeps_none = function(w, draw)
			local repo = draw(g.sampled_from({ "shop", "tools" }))
			local ready = ready_for(w, repo)
			t.assume(#ready > 0)
			local ids = {}
			for _, pending in ipairs(ready) do
				table.insert(ids, pending.id)
			end
			w.run:action("act", { act = { act = "drop", ids = ids } })
			t.equal(#ready_for(w, repo), 0)
		end,
	},
	invariant = check_items,
}, { cases = 30 })

t.case("an import's ready notes are the item, and keeping them takes it away", function()
	local w = world()
	claude_note(w.files, FOLDERS.shop, "make-check", "Run `make check`.")
	t.equal(w.run:project_data().inbox, nil, "before an import, nothing waits")
	imports_now(w)
	local items = items_of(w)
	t.equal(#items, 1)
	local item = items[1]
	t.equal(item.id, "import:shop")
	t.equal(item.line, "1 note is ready to look at in shop")
	t.equal(item.prompt, "Other agents know this repository")
	t.equal(t.ui.has_text(item.detail, "Claude Code kept 1 note for ~/work/shop."), true)
	t.equal(item.actions[1].label, "Keep 1 note")
	w.run:action(item.actions[1].action, item.actions[1].args)
	t.equal(w.run:project_data().inbox, nil)
	t.equal(w.run:project_data().notes, 1, "the note is the project's now")
	t.equal(json.decode(w.run.files[USER_NOTES .. "/import/kept.json"]).kept, 1, "the review page says what keeping did")
end)

t.case("not now leaves the notes on the review page, and new ones wait anew", function()
	local w = world()
	claude_note(w.files, FOLDERS.tools, "a", "The first holds.")
	imports_now(w)
	local item = items_of(w)[1]
	t.equal(item.id, "import:tools")
	w.run:action("act", item.actions[2].args)
	t.equal(items_of(w), {})
	t.equal(#ready_for(w, "tools"), 1, "nothing is dropped")
	claude_note(w.files, FOLDERS.tools, "b", "The second holds.")
	imports_now(w)
	t.equal(items_of(w)[1].line, "2 notes are ready to look at in tools")
end)

t.case("a project of one repository does not name it", function()
	local imports = {
		pending = { { id = "p-1", type = "fact", title = "A", description = "a", repo = "shop", keep = true, flags = {} } },
		banners = { shop = { folder = "~/work/shop", saved = { { "claude_code", 1 } }, ready = 1 } },
	}
	t.equal(ui_import.inbox({ "shop" }, imports)[1].line, "1 note is ready to look at")
	t.equal(ui_import.inbox({ "site" }, imports), {}, "another project's repository")
	t.equal(ui_import.inbox({ "shop" }, { pending = imports.pending, banners = {} }), {}, "left for later")
end)

local SIZES = { "desktop", "phone" }

t.screen("the item's detail lays out cleanly on the desktop and a phone", function(app)
	local pending = {}
	for n = 1, 6 do
		table.insert(pending, {
			id = "p-" .. n,
			type = n % 2 == 0 and "preference" or "gotcha",
			title = string.rep("A note with a long title ", n),
			description = string.rep("What it says, at some length, so that it wraps on a phone. ", n),
			repo = "shop",
			keep = n % 3 ~= 0,
			flags = { secret = n == 3, disagrees = n == 4 and "uses-cargo-test" or nil, replaces = n == 5 and "old-note" or nil },
		})
	end
	local imports = {
		pending = pending,
		banners = { shop = { folder = "~/work/shop", saved = { { "claude_code", 9 }, { "codex", 4 } }, ready = 6 } },
	}
	for _, size in ipairs(SIZES) do
		app[size](app)
		for _, repositories in ipairs({ { "shop" }, { "shop", "tools" } }) do
			app:render_tree(ui_import.inbox(repositories, imports)[1].detail)
			app:assert_layout_clean()
		end
	end
end)
