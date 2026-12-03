-- Notes are a project's, and the person's (ADR 0076): every project
-- (with 0, 1, or N repositories) has one shared store, a run searches
-- its project and the person's scope, bare ids belong to the project,
-- `user:` ids belong to the person, and a note of another project is
-- never found, read or listed.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local memory = require("memory")

-- Projects with 0, 1, 2, and 3 repositories, including overlapping ids
-- and a repository named `user`.
local PROJECTS = { "empty", "alpha", "alpha-2", "beta" }
local REPOS = {
	empty = {},
	alpha = { "core" },
	["alpha-2"] = { "lib", "lib-docs" },
	beta = { "api", "user", "web" },
}
local USER_NOTES = "/heiko/data/heiko-memory"

local function project_folder(project)
	return USER_NOTES .. "/projects/" .. project
end

local function repo_folder(repo)
	return "/heiko/repos/" .. repo
end

-- A world on one filesystem; `notes` is the model: each project's
-- notes, and the person's (`you`), as id to title.
local function world()
	local w = { files = {}, notes = { you = {} }, n = 0 }
	for _, project in ipairs(PROJECTS) do
		w.notes[project] = {}
	end
	return w
end

-- A hook of `project`. It reaches the project's shared memory store and
-- the person's store, and no other project's.
local function run_in(w, project, state)
	local names = REPOS[project]
	local all, reached, listed = {}, {}, {}
	for _, name in ipairs(names) do
		table.insert(all, { name = name })
		reached[name] = repo_folder(name)
	end
	for _, each in ipairs(PROJECTS) do
		for _, name in ipairs(REPOS[each]) do
			table.insert(listed, { id = "id-" .. name, name = name, project = each, folder = "/work/" .. name })
		end
	end
	local roots = { [memory.DATA] = USER_NOTES }
	if names[1] then
		roots[memory.REPOSITORY] = repo_folder(names[1]) .. "/" .. memory.FOLDER
	end
	return t.run({
		project = project,
		project_name = "The " .. project,
		run_repos = all,
		project_repos = all,
		roots = roots,
		repositories = reached,
		repos = listed,
		files = w.files,
		state = state,
	})
end

local function sorted(set)
	local out = {}
	for key in pairs(set) do
		table.insert(out, key)
	end
	table.sort(out)
	return out
end

-- What a hook of `project` should find: the project's notes (bare ids),
-- and with `with_you` the person's (`user:` ids).
local function expected(w, project, with_you)
	local out = {}
	for id, title in pairs(w.notes[project]) do
		out[id] = title
	end
	if with_you then
		for id, title in pairs(w.notes.you) do
			out["user:" .. id] = title
		end
	end
	return out
end

-- Writes a new note in a run of `project`, to the project's scope or
-- the person's: where it landed, and its id.
local function write(w, project, scope)
	w.n += 1
	local title = "Keeps zanzibar " .. project .. " number " .. w.n
	local run = run_in(w, project)
	local _, saved = run:tool("memory_write", {
		type = "fact",
		title = title,
		description = "about zanzibar",
		body = "The zanzibar holds.",
		scope = scope,
	})
	local bucket = scope == "user" and "you" or project
	local id = string.gsub(saved.id, "^user:", "")
	local want_id = scope == "user" and ("user:" .. id) or id
	t.equal(saved.id, want_id, "a new note's id")
	t.equal(w.notes[bucket][id], nil, "a new note")
	w.notes[bucket][id] = title
	local dir = scope == "user" and USER_NOTES or project_folder(project)
	t.equal(w.files[dir .. "/fact/" .. id .. ".md"] ~= nil, true, "the file of " .. id .. " in " .. dir)
	return bucket, id
end

-- A project's notes are its own and the person's, never another
-- project's.
local function own_only(w, project)
	local run = run_in(w, project)
	local _, found = run:tool("memory_search", { query = "zanzibar", limit = 20 })
	local got = {}
	for at, id in ipairs(found.ids) do
		got[id] = found.titles[at]
	end
	t.equal(got, expected(w, project, true), "what a run of " .. project .. " finds")
	local page = run_in(w, project)
	local want = expected(w, project, false)
	local listed = {}
	for _, row in ipairs(t.ui.find(page:page("notes", {}), "note")) do
		listed[row.to.params.note] = row.title
	end
	t.equal(listed, want, "what the page of " .. project .. " lists")
	local data = page:project_data()
	t.equal(data.notes, #sorted(want))
	t.equal(data.nav.detail, heiko.count.plural(#sorted(want), "note"))
end

local function a_note(w, draw)
	local all = {}
	for _, project in ipairs(PROJECTS) do
		for _, id in ipairs(sorted(w.notes[project])) do
			table.insert(all, { bucket = project, id = id })
		end
	end
	for _, id in ipairs(sorted(w.notes.you)) do
		table.insert(all, { bucket = "you", id = id })
	end
	t.assume(#all > 0)
	return draw(g.sampled_from(all))
end

t.machine("a project's notes are its own and the person's", {
	init = world,
	steps = 14,
	rules = {
		writes = {
			weight = 4,
			run = function(w, draw)
				local project = draw(g.sampled_from(PROJECTS))
				write(w, project, draw(g.sampled_from({ "project", "repository", "user" })))
			end,
		},
		reads = {
			weight = 2,
			run = function(w, draw)
				local item = a_note(w, draw)
				local project = draw(g.sampled_from(PROJECTS))
				local run = run_in(w, project)
				local id = item.bucket == "you" and ("user:" .. item.id) or item.id
				local ok, read = pcall(run.tool, run, "memory_read", { id = id })
				local mine = item.bucket == "you" or item.bucket == project
				t.equal(ok, mine, id .. " read in " .. project .. ": " .. tostring(read))
				if ok then
					t.contains(read, w.notes[item.bucket][item.id])
				end
			end,
		},
		updates = function(w, draw)
			local item = a_note(w, draw)
			t.assume(item.bucket ~= "you")
			local run = run_in(w, item.bucket)
			local title = w.notes[item.bucket][item.id]
			local _, saved = run:tool("memory_write", {
				type = "fact",
				title = title,
				description = "about zanzibar",
				body = "The zanzibar holds still.",
				id = item.id,
			})
			t.equal({ saved.id, saved.action }, { item.id, "updated" })
		end,
		opens = function(w, draw)
			local item = a_note(w, draw)
			t.assume(item.bucket ~= "you")
			local title = w.notes[item.bucket][item.id]
			local recalled = { id = item.id, title = title }
			local run = run_in(w, item.bucket, { log = { { kind = "recalled", notes = { recalled } } } })
			local to = t.ui.find(run:view().notes.m0.body, "link")[1].to
			t.equal(to.params.project, item.bucket)
			local open = run_in(w, item.bucket):page("notes", { note = to.params.note })
			t.equal(t.ui.find(open, "title")[1].text, title)
		end,
	},
	invariant = function(w)
		for _, project in ipairs(PROJECTS) do
			own_only(w, project)
		end
	end,
}, { cases = 40 })

t.case("a 0-repo project has its own shared memory store", function()
	local w = world()
	local _, id = write(w, "empty", "project")
	local run = run_in(w, "empty")
	t.contains(run:tool("memory_read", { id = id }), w.notes.empty[id])
	t.equal(run:project_data().notes, 1)
end)

t.case("a project shares one store across all its repositories and keeps user notes separate", function()
	local w = world()
	local _, first = write(w, "beta", "project")
	local _, second = write(w, "beta", "repository")
	local _, you = write(w, "alpha", "user")
	write(w, "alpha", "project")
	local _, found = run_in(w, "beta"):tool("memory_search", { query = "zanzibar", limit = 20 })
	local got = {}
	for _, id in ipairs(found.ids) do
		got[id] = true
	end
	t.equal(got, { [first] = true, [second] = true, ["user:" .. you] = true })
end)

t.case("a note of another project is not found, read or listed", function()
	local w = world()
	local _, id = write(w, "alpha", "project")
	local run = run_in(w, "alpha-2")
	t.equal(run:tool("memory_search", { query = "zanzibar" }), "No notes match.")
	t.errors(function()
		run:tool("memory_read", { id = id })
	end, "no note is called")
	t.equal(#t.ui.find(run:page("notes", {}), "note"), 0)
	t.equal(run:project_data().notes, 0)
end)

t.case("a run starts with the project's single index", function()
	local w = world()
	run_in(w, "alpha-2"):tool("memory_write", { type = "index", title = "Index", description = "map", body = "- shared things" })
	local started = run_in(w, "alpha-2"):start({ input = "hello", model = "m" })
	local context = json.encode(started)
	t.contains(context, '<index scope=\\"project\\">\\n- shared things')
end)

t.case("an edit marks the project's notes about the file", function()
	local w = world()
	run_in(w, "alpha-2"):tool("memory_write", {
		type = "fact",
		title = "The lane file",
		description = "d",
		body = "b",
		links = { { to = "src/lane.rs", type = "about" } },
	})
	local run = run_in(w, "alpha-2")
	run:after_tool_result({ name = "edit", args = { path = "src/lane.rs" } })
	t.contains(run:tool("memory_read", { id = "the-lane-file" }), "May be stale")
end)
