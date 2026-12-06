-- Reading the skills folders: each folder in one with a `SKILL.md`, its
-- frontmatter, and what a run's instructions say of them. Each read is a
-- command a hook awaits, so these run only inside a hook.
local heiko = require("heiko")
local cmd = heiko.cmd

local scan = {}

-- The file in a skill's folder that holds its frontmatter and
-- instructions.
scan.SKILL_FILE = "SKILL.md"

-- A name the model loads a skill by: lower-case letters, digits and
-- hyphens, as other agents' skills are named, at most this long.
scan.NAME_LIMIT = 64

-- How much of a description the instructions take, in characters.
scan.DESCRIPTION_LIMIT = 1024

-- Maximum characters of `# Skills` text before remaining skills are listed by
-- name only (~2,000 tokens).
scan.SECTION_BUDGET_CHARS = 8000

-- How many files a skill's folder is counted up to: more say "many".
scan.FILES_LIMIT = 1000

-- Safety bounds when walking a skill's folder so symlink cycles terminate.
scan.MAX_DEPTH = 16
scan.DIRS_LIMIT = 500

-- The heading the list goes under in a run's instructions.
scan.HEADING = "# Skills"

-- The prefix of a principle's name. Principles are listed apart in a
-- run's instructions, and left out of the composer's menu: the model
-- applies them, and the person rarely asks for one by name.
scan.PRINCIPLE = "principle-"

-- The tools' names, as the model calls them.
scan.TOOL = "skill"
scan.SEARCH_TOOL = "search_skills"

-- `text` on one line, its runs of white space one space, cut to
-- `DESCRIPTION_LIMIT` characters and an ellipsis after them.
function scan.one_line(text)
	local line, more = heiko.text.prefix(heiko.text.one_line(text), scan.DESCRIPTION_LIMIT)
	return more and (line .. "…") or line
end

-- `text` quoted as Rust's `{:?}` writes a string: the quotes, backslash
-- and control characters escaped.
function scan.quoted(text)
	local out = {}
	for _, point in utf8.codes(text) do
		if point == 0x22 then
			table.insert(out, '\\"')
		elseif point == 0x5C then
			table.insert(out, "\\\\")
		elseif point == 0x0A then
			table.insert(out, "\\n")
		elseif point == 0x0D then
			table.insert(out, "\\r")
		elseif point == 0x09 then
			table.insert(out, "\\t")
		elseif point == 0x00 then
			table.insert(out, "\\0")
		elseif point < 0x20 or point == 0x7F then
			table.insert(out, string.format("\\u{%x}", point))
		else
			table.insert(out, utf8.char(point))
		end
	end
	return '"' .. table.concat(out) .. '"'
end

-- Whether `name` is one a skill can have: nil, or why not.
function scan.check_name(name)
	local fits = #name > 0
		and #name <= scan.NAME_LIMIT
		and string.find(name, "^[a-z0-9%-]+$") ~= nil
		and string.sub(name, 1, 1) ~= "-"
		and string.sub(name, -1) ~= "-"
	if fits then
		return nil
	end
	return string.format(
		"its name, %s, is not lower-case letters, digits and hyphens, up to %d",
		scan.quoted(name),
		scan.NAME_LIMIT
	)
end

-- What a files command raised, past the path it names: "Cannot read <path>:
-- <why>" says <why>.
local function why_of(raised)
	local text = tostring(raised)
	return string.match(text, "^Cannot read .-: (.*)$") or text
end

-- The files under `folder`, counted up to `FILES_LIMIT`, bounded by
-- `MAX_DEPTH` and `DIRS_LIMIT` so symlink cycles cannot loop forever.
local function count_files(folder)
	local count = 0
	local dirs = 0
	local todo = { { path = folder, depth = 0 } }
	while #todo > 0 and dirs < scan.DIRS_LIMIT do
		local batch = {}
		local items = {}
		while #todo > 0 and dirs < scan.DIRS_LIMIT do
			local item = table.remove(todo)
			dirs += 1
			table.insert(items, item)
			table.insert(batch, cmd.files.list(item.path))
		end
		local answers = heiko.all(batch)
		for i, ans in ipairs(answers) do
			if ans.ok then
				local item = items[i]
				for _, entry in ipairs(ans.values[1] or {}) do
					if entry.dir then
						if item.depth < scan.MAX_DEPTH then
							table.insert(todo, { path = item.path .. "/" .. entry.name, depth = item.depth + 1 })
						end
					else
						count += 1
						if count >= scan.FILES_LIMIT then
							return count
						end
					end
				end
			end
		end
	end
	return count
end

-- Parses one skill's folder from a pre-fetched `frontmatter` answer `{ ok, front, err }`.
local function parse_skill(dir, name, ok, front)
	local folder = dir .. "/" .. name
	if not ok then
		return nil, "cannot read " .. scan.SKILL_FILE .. ": " .. why_of(front)
	end
	if front.error ~= nil then
		return nil, front.error
	end
	local given = {}
	local ignored = {}
	for _, key in ipairs(front.keys or {}) do
		if key.key == "name" or key.key == "description" then
			if key.kind == "other" then
				return nil, "its " .. key.key .. " is not text"
			end
			given[key.key] = key.kind ~= "null" and key.text or nil
		else
			table.insert(ignored, key.key)
		end
	end
	local skill_name = given.name or name
	local wrong = scan.check_name(skill_name)
	if wrong then
		return nil, wrong
	end
	local description = given.description and scan.one_line(given.description) or ""
	if description == "" then
		return nil,
			scan.SKILL_FILE
				.. " has no description in its frontmatter; the model picks skills by their description"
	end
	return {
		name = skill_name,
		description = description,
		dir = folder,
		files = count_files(folder),
		ignored = array(ignored),
		builtin = false,
	}
end

-- One skill's folder, `name` in `dir`: the skill, or nil and why it is
-- not one.
function scan.read(dir, name)
	local folder = dir .. "/" .. name
	local ok, front = pcall(heiko.await, cmd.files.frontmatter(folder .. "/" .. scan.SKILL_FILE))
	return parse_skill(dir, name, ok, front)
end

-- `dir`'s skills: every folder in it, by name, with a `SKILL.md` that has
-- a description. A folder without one, or with a name another skill
-- has, is a problem. A missing folder holds nothing.
function scan.scan(dir)
	local skills = { dir = dir, found = array({}), problems = array({}) }
	local ok, entries = pcall(heiko.await, cmd.files.list(dir))
	if not ok then
		return skills
	end
	local folders = {}
	for _, entry in ipairs(entries) do
		-- A link to a folder counts: skills are often linked in.
		if entry.dir and string.sub(entry.name, 1, 1) ~= "." then
			table.insert(folders, entry.name)
		end
	end
	table.sort(folders)
	if #folders == 0 then
		return skills
	end
	local commands = {}
	for _, name in ipairs(folders) do
		table.insert(commands, cmd.files.frontmatter(dir .. "/" .. name .. "/" .. scan.SKILL_FILE))
	end
	local answers = heiko.all(commands)
	local names = {}
	for i, name in ipairs(folders) do
		local ans = answers[i]
		local skill, why = parse_skill(dir, name, ans.ok, ans.ok and ans.values[1] or ans.error)
		if skill and not names[skill.name] then
			names[skill.name] = true
			table.insert(skills.found, skill)
		elseif skill then
			table.insert(skills.problems, {
				dir = dir .. "/" .. name,
				reason = "another skill is named " .. skill.name .. "; this one is not offered",
			})
		else
			table.insert(skills.problems, { dir = dir .. "/" .. name, reason = why })
		end
	end
	table.sort(skills.found, function(a, b)
		return a.name < b.name
	end)
	return skills
end

-- The person's skills in `dir`, and those heiko ships in `builtins`, each
-- folder in turn, that the person has none of the same name of.
function scan.all(dir, builtins)
	local skills = dir and scan.scan(dir) or { dir = nil, found = array({}), problems = array({}) }
	local mine = {}
	for _, skill in ipairs(skills.found) do
		mine[skill.name] = true
	end
	local shipped = {}
	for _, folder in ipairs(builtins) do
		local found = scan.scan(folder)
		for _, skill in ipairs(found.found) do
			if shipped[skill.name] then
				-- Two folders heiko ships with one name: as a folder holding
				-- both would say.
				table.insert(found.problems, {
					dir = skill.dir,
					reason = "another skill is named " .. skill.name .. "; this one is not offered",
				})
			elseif not mine[skill.name] then
				shipped[skill.name] = true
				skill.builtin = true
				table.insert(skills.found, skill)
			else
				shipped[skill.name] = true
			end
		end
		for _, problem in ipairs(found.problems) do
			table.insert(skills.problems, problem)
		end
	end
	table.sort(skills.found, function(a, b)
		return a.name < b.name
	end)
	return skills
end

-- The kinds of skill a run's instructions list apart, by the prefix of
-- their names: each kind's heading, and what it tells the model to do.
-- The rest are listed first, under none.
scan.KINDS = {
	{
		prefix = scan.PRINCIPLE,
		heading = "## Principles",
		intro = "Engineering principles. Each line says when the principle applies and what it asks; load one with `" .. scan.TOOL .. "` when it applies.",
	},
	{
		prefix = "playbook-",
		heading = "## Playbooks",
		intro = "Procedures for common kinds of task. Load one with `" .. scan.TOOL .. "` when useful.",
	},
}

local function kind_of(skill)
	for at, kind in ipairs(scan.KINDS) do
		if string.sub(skill.name, 1, #kind.prefix) == kind.prefix then
			return at
		end
	end
	return nil
end

-- What a run's instructions say of `skills`: how to load one, then each
-- by name and description up to `budget_chars` (default
-- `SECTION_BUDGET_CHARS`), the kinds under their headings, and any
-- remaining skills by name after them. Nil when there are none.
function scan.section(skills, budget_chars)
	if #skills.found == 0 then
		return nil
	end
	local budget = budget_chars or scan.SECTION_BUDGET_CHARS
	local text = scan.HEADING
		.. "\n\n"
		.. "Skills are instructions for particular tasks, kept in folders outside the workspace. When a task fits a skill's description, call `"
		.. scan.TOOL
		.. "` with its name before you start, and follow what it says. Its folder may hold scripts and references it names: read and run them from there. A message that starts with `/name` asks for that skill: load it first, then do what the message says after the name.\n"
	local function line(skill)
		return "\n- " .. skill.name .. ": " .. skill.description
	end
	local included = 0
	local omitted = {}
	local overflowed = false
	local function try_add(prefix, entry, skill)
		if overflowed then
			table.insert(omitted, skill.name)
			return false
		end
		local base = prefix ~= nil and (string.gsub(text, "%s+$", "") .. prefix) or text
		local candidate = base .. entry
		if included > 0 and #candidate > budget then
			overflowed = true
			table.insert(omitted, skill.name)
			return false
		end
		text = candidate
		included += 1
		return true
	end
	for _, skill in ipairs(skills.found) do
		if kind_of(skill) == nil then
			try_add(nil, line(skill), skill)
		end
	end
	for at, kind in ipairs(scan.KINDS) do
		local opened = false
		for _, skill in ipairs(skills.found) do
			if kind_of(skill) == at then
				local prefix = not opened and ("\n\n" .. kind.heading .. "\n\n" .. kind.intro .. "\n") or nil
				if try_add(prefix, line(skill), skill) then
					opened = true
				end
			end
		end
	end
	if #omitted > 0 then
		table.sort(omitted)
		text = string.gsub(text, "%s+$", "")
			.. "\n\nAlso available (use `"
			.. scan.SEARCH_TOOL
			.. "` to search descriptions or `"
			.. scan.TOOL
			.. "` to load by name): "
			.. table.concat(omitted, ", ")
			.. "."
	end
	return text
end

-- Searches `found` skills (`{ name, description }`) by `query`, returning up
-- to `limit` (default 8, 1..50) matching entries ranked by name/description
-- match. An empty query returns the first `limit` skills in order.
function scan.search(found, query, limit)
	local cap = math.max(1, math.min(50, math.floor(tonumber(limit) or 8)))
	local trimmed = string.lower(heiko.text.trim(tostring(query or "")))
	if trimmed == "" then
		local out = {}
		for i = 1, math.min(#found, cap) do
			table.insert(out, { name = found[i].name, description = found[i].description })
		end
		return array(out)
	end
	local terms = {}
	for word in string.gmatch(trimmed, "%S+") do
		table.insert(terms, word)
	end
	local scored = {}
	for _, skill in ipairs(found) do
		local name = string.lower(skill.name)
		local desc = string.lower(skill.description)
		local score = 0
		if name == trimmed then
			score += 100
		elseif string.sub(name, 1, #trimmed) == trimmed then
			score += 30
		end
		for _, term in ipairs(terms) do
			if string.find(name, term, 1, true) ~= nil then
				score += 10
			end
			if string.find(desc, term, 1, true) ~= nil then
				score += 3
			end
		end
		if score > 0 then
			table.insert(scored, {
				score = score,
				name = skill.name,
				description = skill.description,
			})
		end
	end
	table.sort(scored, function(a, b)
		if a.score ~= b.score then
			return a.score > b.score
		end
		return a.name < b.name
	end)
	local out = {}
	for i = 1, math.min(#scored, cap) do
		table.insert(out, { name = scored[i].name, description = scored[i].description })
	end
	return array(out)
end

return scan
