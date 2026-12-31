-- The folders that are no skill, on the Skills page: a row for each, with
-- why it is none, while any such folder is there; none once each is fixed
-- or removed, and none for folders that are skills.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen

local function skill(name, description)
	return "---\nname: " .. name .. "\ndescription: " .. description .. "\n---\n\nDo it.\n"
end

-- What a folder may hold: a skill, or one of the ways it is none.
local KINDS = {
	good = function(name)
		return skill(name, "Does " .. name)
	end,
	no_description = function(name)
		return "---\nname: " .. name .. "\n---\n"
	end,
	plain = function()
		return "no frontmatter"
	end,
	bad_name = function()
		return skill("Bad Name", "x")
	end,
}

-- The app, with the person's folders `folders`: `{ [name] = kind }`.
local function app_of(folders)
	local files = {}
	for name, kind in pairs(folders) do
		files["/s/" .. name .. "/SKILL.md"] = KINDS[kind](name)
	end
	local r = t.run({ files = files, roots = { ["shared-skills"] = "/s" } })
	return r:app(), r
end

-- The folders the page refuses, by name.
local function refused(app, r)
	local names = {}
	local bad = t.ui.find(r:app_page(app), "toned", function(node) return node.tone == "bad" end)
	for _, name in ipairs(bad) do
		table.insert(names, name.text)
	end
	table.sort(names)
	return names
end

local function names_of(folders)
	local names = {}
	for name, kind in pairs(folders) do
		if kind ~= "good" then
			table.insert(names, name)
		end
	end
	table.sort(names)
	return names
end

t.property("each folder that is no skill has one row, and skills none", function(draw)
	local folders = draw(g.dicts(g.from_regex("[a-z]{1,6}", { fullmatch = true }), g.sampled_from({ "good", "no_description", "plain", "bad_name" }), { max = 6 }))
	local good = 0
	for _, kind in pairs(folders) do
		if kind == "good" then
			good += 1
		end
	end
	local app, r = app_of(folders)
	-- The row in the sidebar counts the skills and carries no mark.
	t.equal(app.nav, { detail = heiko.count.plural(good, "skill") })
	t.equal(refused(app, r), names_of(folders))
	-- Each fixed or removed, its row is gone.
	for _, name in ipairs(names_of(folders)) do
		folders[name] = draw(g.booleans()) and "good" or nil
		local now_app, now = app_of(folders)
		t.equal(refused(now_app, now), names_of(folders))
	end
end, { cases = 100 })

t.case("a folder that is no skill says why, and where it is", function()
	local app, r = app_of({ notes = "plain" })
	t.equal(refused(app, r), { "notes" })
	local page = json.encode(r:app_page(app))
	t.contains(page, "SKILL.md does not start with frontmatter (---)")
	t.contains(page, "/s/notes")
end)
