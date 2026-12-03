-- Notes are a repository's, and a project's notes are those of all its
-- repositories and the person's: a run searches exactly those, a new
-- note lands in the run's home repository, the project's page lists the
-- repositories' together, and a note of another project's repository is
-- never found, read or listed.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local memory = require("memory")

-- Project ids where one starts with another; a repository called as the
-- person's scope is, and one whose name holds another's.
local PROJECTS = { "alpha", "alpha-2", "beta" }
local REPOS = {
	alpha = { "core" },
	["alpha-2"] = { "lib", "lib-docs" },
	beta = { "api", "user", "web" },
}
local USER_NOTES = "/heiko/data/heiko-memory"

-- Where heiko keeps a repository's own files.
local function folder(repo)
	return "/heiko/repos/" .. repo
end

-- A world on one filesystem; `notes` is the model: each repository's
-- notes, and the person's (`you`), as id to title.
local function world()
	local w = { files = {}, notes = { you = {} }, n = 0 }
	for _, project in ipairs(PROJECTS) do
		for _, repo in ipairs(REPOS[project]) do
			w.notes[repo] = {}
		end
	end
	return w
end

-- A hook of `project` whose home is its repository number `home`: a
-- run's, or with `home` 1 a hook of the project. It reaches the
-- project's repositories' folders, and no other project's.
local function run_in(w, project, home, state)
	local names = REPOS[project]
	local repos, all, reached, listed = { { name = names[home] } }, {}, {}, {}
	for at, name in ipairs(names) do
		table.insert(all, { name = name })
		reached[name] = folder(name)
		if at ~= home then
			table.insert(repos, { name = name })
		end
	end
	for _, each in ipairs(PROJECTS) do
		for _, name in ipairs(REPOS[each]) do
			table.insert(listed, { id = "id-" .. name, name = name, project = each, folder = "/work/" .. name })
		end
	end
	return t.run({
		project = project,
		project_name = "The " .. project,
		run_repos = repos,
		project_repos = all,
		roots = { [memory.REPOSITORY] = folder(names[home]) .. "/" .. memory.FOLDER, [memory.DATA] = USER_NOTES },
		repositories = reached,
		repos = listed,
		files = w.files,
		state = state,
	})
end

-- The id a hook whose home is `home` calls the note `id` of `repo`.
local function id_from(home, repo, id)
	if repo == "you" then
		return "user:" .. id
	elseif repo == home then
		return id
	end
	return "@" .. repo .. ":" .. id
end

local function sorted(set)
	local out = {}
	for key in pairs(set) do
		table.insert(out, key)
	end
	table.sort(out)
	return out
end

-- What a hook of `project` with the home `home` should find: the notes
-- of the project's repositories, and with `with_you` the person's, by
-- the id it calls each.
local function expected(w, project, home, with_you)
	local out = {}
	for _, repo in ipairs(REPOS[project]) do
		for id, title in pairs(w.notes[repo]) do
			out[id_from(REPOS[project][home], repo, id)] = title
		end
	end
	if with_you then
		for id, title in pairs(w.notes.you) do
			out["user:" .. id] = title
		end
	end
	return out
end

-- Writes a new note in a run of `project` whose home is `home`, to the
-- repository's scope or the person's: where it landed, and its id.
local function write(w, project, home, scope)
	w.n += 1
	local title = "Keeps zanzibar " .. project .. " number " .. w.n
	local run = run_in(w, project, home)
	local _, saved = run:tool("memory_write", { type = "fact", title = title, description = "about zanzibar", body = "The zanzibar holds.", scope = scope })
	local repo = scope == "user" and "you" or REPOS[project][home]
	local id = string.gsub(saved.id, "^user:", "")
	t.equal(saved.id, id_from(REPOS[project][home], repo, id), "a new note's id")
	t.equal(w.notes[repo][id], nil, "a new note")
	w.notes[repo][id] = title
	-- Its file is in the home repository's folder, or the person's.
	local dir = repo == "you" and USER_NOTES or (folder(repo) .. "/" .. memory.FOLDER)
	t.equal(w.files[dir .. "/fact/" .. id .. ".md"] ~= nil, true, "the file of " .. id .. " in " .. dir)
	return repo, id
end

-- A project's notes are exactly those of its repositories and the
-- person's, from each of its repositories.
local function own_only(w, project)
	for home = 1, #REPOS[project] do
		local run = run_in(w, project, home)
		local _, found = run:tool("memory_search", { query = "zanzibar", limit = 20 })
		local got = {}
		for at, id in ipairs(found.ids) do
			got[id] = found.titles[at]
		end
		t.equal(got, expected(w, project, home, true), "what a run of " .. project .. " in " .. REPOS[project][home] .. " finds")
	end
	-- The project's page: its repositories' notes together, each opening
	-- by the name the page has for it.
	local page = run_in(w, project, 1)
	local want = expected(w, project, 1, false)
	local listed = {}
	for _, row in ipairs(t.ui.find(page:page("notes", {}), "note")) do
		listed[row.to.params.note] = row.title
	end
	t.equal(listed, want, "what the page of " .. project .. " lists")
	local data = page:project_data()
	t.equal(data.notes, #sorted(want))
	t.equal(data.nav.detail, heiko.count.plural(#sorted(want), "note"))
end

local function a_run(draw)
	local project = draw(g.sampled_from(PROJECTS))
	return project, draw(g.integers({ min = 1, max = #REPOS[project] }))
end

-- A note of any repository, or of the person: `{ repo, id, project }`.
local function a_note(w, draw)
	local all = {}
	for _, project in ipairs(PROJECTS) do
		for _, repo in ipairs(REPOS[project]) do
			for _, id in ipairs(sorted(w.notes[repo])) do
				table.insert(all, { repo = repo, id = id, project = project })
			end
		end
	end
	for _, id in ipairs(sorted(w.notes.you)) do
		table.insert(all, { repo = "you", id = id })
	end
	t.assume(#all > 0)
	return draw(g.sampled_from(all))
end

t.machine("a project's notes are its repositories' and the person's", {
	init = world,
	steps = 14,
	rules = {
		writes = {
			weight = 4,
			run = function(w, draw)
				local project, home = a_run(draw)
				write(w, project, home, draw(g.sampled_from({ "repository", "repository", "user" })))
			end,
		},
		reads = {
			weight = 2,
			run = function(w, draw)
				-- Any note, from any run, by each name it could have there.
				local note = a_note(w, draw)
				local project, home = a_run(draw)
				local run = run_in(w, project, home)
				local mine = note.repo == "you" or note.project == project
				for _, id in ipairs({ id_from(REPOS[project][home], note.repo, note.id), "@" .. note.repo .. ":" .. note.id, note.id }) do
					local ok, read = pcall(run.tool, run, "memory_read", { id = id })
					local there = expected(w, project, home, true)[id] ~= nil
						or (note.project == project and id == "@" .. note.repo .. ":" .. note.id)
					t.equal(ok, there, id .. " read in " .. project .. ": " .. tostring(read))
					if ok then
						t.equal(mine, true, "a note of " .. tostring(note.project) .. " read in " .. project)
						t.contains(read, w.notes[note.repo][note.id])
					end
				end
			end,
		},
		updates = function(w, draw)
			-- A note of the project, from a run in any of its repositories:
			-- it stays in the repository it is in.
			local note = a_note(w, draw)
			t.assume(note.repo ~= "you")
			local home = draw(g.integers({ min = 1, max = #REPOS[note.project] }))
			local run = run_in(w, note.project, home)
			local id = id_from(REPOS[note.project][home], note.repo, note.id)
			local title = w.notes[note.repo][note.id]
			local _, saved = run:tool("memory_write", { type = "fact", title = title, description = "about zanzibar", body = "The zanzibar holds still.", id = id })
			t.equal({ saved.id, saved.action }, { id, "updated" })
		end,
		opens = function(w, draw)
			-- A note a run recalled opens on the project's page, whichever
			-- repository the run's home is.
			local note = a_note(w, draw)
			t.assume(note.repo ~= "you")
			local home = draw(g.integers({ min = 1, max = #REPOS[note.project] }))
			local title = w.notes[note.repo][note.id]
			local recalled = { id = id_from(REPOS[note.project][home], note.repo, note.id), title = title }
			local run = run_in(w, note.project, home, { log = { { kind = "recalled", notes = { recalled } } } })
			local to = t.ui.find(run:view().notes.m0.body, "link")[1].to
			t.equal(to.params.project, note.project)
			local open = run_in(w, note.project, 1):page("notes", { note = to.params.note })
			t.equal(t.ui.find(open, "title")[1].text, title)
		end,
	},
	invariant = function(w)
		for _, project in ipairs(PROJECTS) do
			own_only(w, project)
		end
	end,
}, { cases = 40 })

t.case("a new note lands in the run's home repository", function()
	local w = world()
	local repo, id = write(w, "alpha-2", 2, "repository")
	t.equal(repo, "lib-docs")
	t.equal(w.files[folder("lib-docs") .. "/heiko-memory/fact/" .. id .. ".md"] ~= nil, true)
	t.equal(w.files[folder("lib") .. "/heiko-memory/fact/" .. id .. ".md"], nil)
	-- In a hook of the project with no run, its first repository.
	local first = write(w, "alpha-2", 1, "repository")
	t.equal(first, "lib")
end)

t.case("a run finds the notes of every repository of its project, and the person's", function()
	local w = world()
	local _, api = write(w, "beta", 1, "repository")
	local _, web = write(w, "beta", 3, "repository")
	local _, you = write(w, "alpha", 1, "user")
	write(w, "alpha", 1, "repository")
	local _, found = run_in(w, "beta", 1):tool("memory_search", { query = "zanzibar", limit = 20 })
	t.equal(found.ids, { api, "@web:" .. web, "user:" .. you })
	-- From the other repository, the same notes by its own names.
	_, found = run_in(w, "beta", 3):tool("memory_search", { query = "zanzibar", limit = 20 })
	t.equal(found.ids, { web, "@api:" .. api, "user:" .. you })
end)

t.case("a note of another project's repository is not found, read or listed", function()
	local w = world()
	local _, id = write(w, "alpha", 1, "repository")
	local run = run_in(w, "alpha-2", 1)
	t.equal(run:tool("memory_search", { query = "zanzibar" }), "No notes match.")
	t.errors(function()
		run:tool("memory_read", { id = id })
	end, "no note is called")
	t.errors(function()
		run:tool("memory_read", { id = "@core:" .. id })
	end, "names no repository of this project")
	t.errors(function()
		run:tool("memory_link", { from = "@core:" .. id, to = "x", type = "relates" })
	end, "names no repository of this project")
	t.equal(#t.ui.find(run:page("notes", {}), "note"), 0)
	t.equal(run:project_data().notes, 0)
end)

t.case("a repository called user keeps its notes apart from the person's", function()
	local w = world()
	local _, repo_note = write(w, "beta", 2, "repository")
	local _, yours = write(w, "beta", 2, "user")
	local run = run_in(w, "beta", 1)
	t.contains(run:tool("memory_read", { id = "@user:" .. repo_note }), w.notes.user[repo_note])
	t.contains(run:tool("memory_read", { id = "user:" .. yours }), w.notes.you[yours])
	t.errors(function()
		run:tool("memory_read", { id = "user:" .. repo_note })
	end, "no note is called")
end)

t.case("a repository whose name starts another's is its own", function()
	local w = world()
	local _, lib = write(w, "alpha-2", 1, "repository")
	local _, docs = write(w, "alpha-2", 2, "repository")
	local run = run_in(w, "alpha-2", 1)
	t.contains(run:tool("memory_read", { id = "@lib-docs:" .. docs }), w.notes["lib-docs"][docs])
	t.contains(run:tool("memory_read", { id = "@lib:" .. lib }), w.notes.lib[lib])
	t.errors(function()
		run:tool("memory_read", { id = "@lib:" .. docs })
	end, "no note is called")
end)

t.case("the project's page says which repository a note outside its first is in", function()
	local w = world()
	local _, lib = write(w, "alpha-2", 1, "repository")
	local _, docs = write(w, "alpha-2", 2, "repository")
	local page = run_in(w, "alpha-2", 1):page("notes", {})
	-- The list of every note, its first tab.
	local function listed(tree)
		return t.ui.find(t.ui.find(tree, "tabs")[1].tabs[1], "note")
	end
	t.equal(t.ui.has_text(page, "lib") and t.ui.has_text(page, "lib-docs"), true)
	local names = {}
	for _, row in ipairs(listed(page)) do
		table.insert(names, row.to.params.note)
	end
	table.sort(names)
	t.equal(names, { "@lib-docs:" .. docs, lib })
	local open = run_in(w, "alpha-2", 1):page("notes", { note = "@lib-docs:" .. docs })
	t.equal(t.ui.find(open, "title")[1].text, w.notes["lib-docs"][docs])
	-- With one repository, nothing says which.
	write(w, "alpha", 1, "repository")
	local alone = run_in(w, "alpha", 1):page("notes", {})
	local rows = listed(alone)
	t.equal(#rows, 1)
	t.equal(string.find(rows[1].age, "core", 1, true), nil)
	local in_docs, says = 0, 0
	for _, row in ipairs(listed(page)) do
		if string.sub(row.age, 1, #"lib-docs · ") == "lib-docs · " then
			in_docs += 1
		end
		if string.find(row.age, " · ", 1, true) then
			says += 1
		end
	end
	t.equal(in_docs, 1)
	t.equal(says, 1, "a note of the first repository says none")
end)

t.case("an update of another repository's note stays in that repository", function()
	local w = world()
	local _, id = write(w, "beta", 3, "repository")
	local title = w.notes.web[id]
	local run = run_in(w, "beta", 1)
	local _, saved = run:tool("memory_write", { type = "fact", title = title, description = "d", body = "The zanzibar moved.", id = "@web:" .. id })
	t.equal({ saved.id, saved.action }, { "@web:" .. id, "updated" })
	t.contains(w.files[folder("web") .. "/heiko-memory/fact/" .. id .. ".md"], "The zanzibar moved.")
	t.equal(w.files[folder("api") .. "/heiko-memory/fact/" .. id .. ".md"], nil)
end)

t.case("a note a run recalled opens by the name the project's page has for it", function()
	local w = world()
	local _, id = write(w, "beta", 3, "repository")
	-- The run's home is web, the project's first repository api.
	local log = { { kind = "recalled", notes = { { id = id, title = "T" }, { id = "@api:x", title = "A" }, { id = "user:y", title = "Y" } } } }
	local slips = t.ui.find(run_in(w, "beta", 3, { log = log }):view().notes.m0.body, "link")
	t.equal(slips[1].to.params, { note = "@web:" .. id, project = "beta" })
	t.equal(slips[2].to.params, { note = "x", project = "beta" })
	t.equal(slips[3].to.params, { note = "y" })
end)

t.case("a run starts with each repository's index, the others under their names", function()
	local w = world()
	run_in(w, "alpha-2", 1):tool("memory_write", { type = "index", title = "Index", description = "map", body = "- lib things" })
	run_in(w, "alpha-2", 2):tool("memory_write", { type = "index", title = "Index", description = "map", body = "- docs things" })
	local started = run_in(w, "alpha-2", 1):start({ input = "hello", model = "m" })
	local context = json.encode(started)
	t.contains(context, '<index scope=\\"repository\\">\\n- lib things')
	t.contains(context, '<index scope=\\"repository\\" repository=\\"lib-docs\\">\\n- docs things')
end)

t.case("an edit marks the home repository's notes about the file, not another's", function()
	local w = world()
	for home = 1, 2 do
		run_in(w, "alpha-2", home):tool("memory_write", {
			type = "fact",
			title = "The lane file " .. home,
			description = "d",
			body = "b",
			links = { { to = "src/lane.rs", type = "about" } },
		})
	end
	local run = run_in(w, "alpha-2", 1)
	run:after_tool_result({ name = "edit", args = { path = "src/lane.rs" } })
	t.contains(run:tool("memory_read", { id = "the-lane-file-1" }), "May be stale")
	t.equal(string.find(run:tool("memory_read", { id = "@lib-docs:the-lane-file-2" }), "May be stale", 1, true), nil)
end)
