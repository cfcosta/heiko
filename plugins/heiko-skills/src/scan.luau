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
-- name only (~1,000 tokens).
scan.SECTION_BUDGET_CHARS = 4000

-- How many files a skill's folder is counted up to: more say "many".
scan.FILES_LIMIT = 1000

-- Safety bounds when walking a skill's folder so symlink cycles terminate.
scan.MAX_DEPTH = 16
scan.DIRS_LIMIT = 500

-- The heading the list goes under in a run's instructions.
scan.HEADING = "# Skills"

-- The prefix of a principle's name. Principles are left out of the
-- composer's menu: the model applies them, and the person rarely asks
-- for one by name.
scan.PRINCIPLE = "principle-"

-- The tool's name, as the model calls it.
scan.TOOL = "skill"

-- `text` on one line, its runs of white space one space, cut to
-- `DESCRIPTION_LIMIT` characters and an ellipsis after them.
function scan.one_line(text)
	local line, more = heiko.text.prefix(heiko.text.one_line(text), scan.DESCRIPTION_LIMIT)
	return more and (line .. "…") or line
end

-- `text` quoted as Rust's `{:?}` writes a string: the quotes, backslash
-- and control characters escaped.
scan.quoted = unicode.debug_quote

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
	local body = heiko.text.trim(heiko.values.opt(front.body) or "")
	return {
		name = skill_name,
		description = description,
		dir = folder,
		files = count_files(folder),
		ignored = array(ignored),
		builtin = false,
	}, nil, body
end

local function duplicate_problem(dir, name)
	return { dir = dir, reason = "another skill is named " .. name .. "; this one is not offered" }
end

local function by_name(a, b)
	return a.name < b.name
end

-- `dir`'s skills: every folder in it, by name, with a `SKILL.md` that has
-- a description. A folder without one, or with a name another skill
-- has, is a problem. A missing folder holds nothing. Also returns a map of
-- `name -> body` for full-text search indexing without bloating app state.
function scan.scan(dir)
	local skills = { dir = dir, found = array({}), problems = array({}) }
	local bodies = {}
	local ok, entries = pcall(heiko.await, cmd.files.list(dir))
	if not ok then
		return skills, bodies
	end
	local folders = {}
	for _, entry in ipairs(entries) do
		-- A link to a folder counts: skills are often linked in.
		if entry.dir and not heiko.text.starts_with(entry.name, ".") then
			table.insert(folders, entry.name)
		end
	end
	table.sort(folders)
	if #folders == 0 then
		return skills, bodies
	end
	local commands = {}
	for _, name in ipairs(folders) do
		table.insert(commands, cmd.files.frontmatter(dir .. "/" .. name .. "/" .. scan.SKILL_FILE))
	end
	local answers = heiko.all(commands)
	local names = {}
	for i, name in ipairs(folders) do
		local ans = answers[i]
		local skill, why, body = parse_skill(dir, name, ans.ok, ans.ok and ans.values[1] or ans.error)
		if skill and not names[skill.name] then
			names[skill.name] = true
			bodies[skill.name] = body or ""
			table.insert(skills.found, skill)
		elseif skill then
			table.insert(skills.problems, duplicate_problem(dir .. "/" .. name, skill.name))
		else
			table.insert(skills.problems, { dir = dir .. "/" .. name, reason = why })
		end
	end
	table.sort(skills.found, by_name)
	return skills, bodies
end

-- The person's skills in `dir`, and those heiko ships in `builtins`, each
-- folder in turn, that the person has none of the same name of.
function scan.all(dir, builtins)
	local skills, bodies
	if dir then
		skills, bodies = scan.scan(dir)
	else
		skills, bodies = { dir = nil, found = array({}), problems = array({}) }, {}
	end
	local mine = {}
	for _, skill in ipairs(skills.found) do
		mine[skill.name] = true
	end
	local shipped = {}
	for _, folder in ipairs(builtins) do
		local found, found_bodies = scan.scan(folder)
		for _, skill in ipairs(found.found) do
			if shipped[skill.name] then
				-- Two folders heiko ships with one name: as a folder holding
				-- both would say.
				table.insert(found.problems, duplicate_problem(skill.dir, skill.name))
			elseif not mine[skill.name] then
				shipped[skill.name] = true
				skill.builtin = true
				bodies[skill.name] = found_bodies[skill.name] or ""
				table.insert(skills.found, skill)
			else
				shipped[skill.name] = true
			end
		end
		for _, problem in ipairs(found.problems) do
			table.insert(skills.problems, problem)
		end
	end
	table.sort(skills.found, by_name)
	return skills, bodies
end

-- What a run's instructions say of `skills`: a flat, one-line-per-skill
-- index up to `budget_chars` (default `SECTION_BUDGET_CHARS`), with any
-- remaining skills named in a compact footer. Nil when there are none.
function scan.section(skills, budget_chars)
	if #skills.found == 0 then
		return nil
	end
	local budget = budget_chars or scan.SECTION_BUDGET_CHARS
	local text = scan.HEADING
		.. "\n\n"
		.. "Read a skill's `"
		.. scan.SKILL_FILE
		.. "` on demand (or call `"
		.. scan.TOOL
		.. "`), and remove it from `.heiko/context.md` when no longer needed. A message starting with `/name` asks for that skill.\n"
	local included = 0
	local omitted = {}
	local overflowed = false
	local function add(skill)
		if overflowed then
			table.insert(omitted, skill.name)
			return
		end
		local path = skill.dir and (skill.dir .. "/" .. scan.SKILL_FILE) or scan.SKILL_FILE
		local candidate = text .. "\n- " .. skill.name .. " (" .. path .. "): " .. skill.description
		if included > 0 and #candidate > budget then
			overflowed = true
			table.insert(omitted, skill.name)
		else
			text = candidate
			included += 1
		end
	end
	-- List the person's own skills before built-ins so user skills are never
	-- crowded out by the section budget.
	for _, skill in ipairs(skills.found) do
		if not skill.builtin then
			add(skill)
		end
	end
	for _, skill in ipairs(skills.found) do
		if skill.builtin then
			add(skill)
		end
	end
	if #omitted > 0 then
		table.sort(omitted)
		text = heiko.text.trim_end(text)
			.. "\n\nAlso available (call `"
			.. scan.TOOL
			.. "` by name or search the skills directory): "
			.. table.concat(omitted, ", ")
			.. "."
	end
	return text
end

return scan
