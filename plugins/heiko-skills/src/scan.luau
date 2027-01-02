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

-- Maximum commands per `heiko.all` call (matches the host's fan-out cap).
scan.ALL_BATCH = 64

local function all_batched(commands)
	local answers = {}
	for start = 1, #commands, scan.ALL_BATCH do
		local finish = math.min(start + scan.ALL_BATCH - 1, #commands)
		local batch = {}
		for i = start, finish do
			table.insert(batch, commands[i])
		end
		local results = heiko.all(batch)
		for _, ans in ipairs(results) do
			table.insert(answers, ans)
		end
	end
	return answers
end

-- The heading the list goes under in a run's instructions.
scan.HEADING = "# Skills"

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

-- The files under `folder`, counted natively in Rust up to `FILES_LIMIT`,
-- bounded by `MAX_DEPTH` and `DIRS_LIMIT` so symlink cycles cannot loop.
function scan.count_files(folder)
	local ok, count = pcall(
		heiko.await,
		cmd.files.count(folder, {
			max_depth = scan.MAX_DEPTH,
			max_dirs = scan.DIRS_LIMIT,
			max_files = scan.FILES_LIMIT,
		})
	)
	return ok and tonumber(count) or 0
end

-- Counts files for every skill in `found`, batched to stay under `heiko.all`'s
-- fan-out cap while running in parallel on the host.
function scan.count_all_files(found)
	if #found == 0 then
		return
	end
	local opts = {
		max_depth = scan.MAX_DEPTH,
		max_dirs = scan.DIRS_LIMIT,
		max_files = scan.FILES_LIMIT,
	}
	local commands = {}
	for _, skill in ipairs(found) do
		table.insert(commands, cmd.files.count(skill.dir, opts))
	end
	local answers = all_batched(commands)
	for i, skill in ipairs(found) do
		local ans = answers[i]
		skill.files = (ans and ans.ok and tonumber(ans.values[1])) or 0
	end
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
		ignored = array(ignored),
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
	local answers = all_batched(commands)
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

-- Whose a skill is, the first to have a name first: the agent's own, the
-- person's (`~/.agents/skills`), which every agent has, and those heiko
-- ships.
scan.SOURCES = { "agent", "person", "heiko" }

-- The skills in `folders`, each `{ dir, source }`, in the order of
-- `SOURCES`. A name an earlier source has shadows the whole folder of a
-- later one; within one source it is a problem.
function scan.all(folders)
	local skills = { found = array({}), problems = array({}) }
	local bodies, taken = {}, {}
	for _, folder in ipairs(folders) do
		local held, texts = scan.scan(folder.dir)
		for _, skill in ipairs(held.found) do
			local by = taken[skill.name]
			if by == nil then
				taken[skill.name] = folder.source
				skill.source = folder.source
				bodies[skill.name] = texts[skill.name] or ""
				table.insert(skills.found, skill)
			elseif by == folder.source then
				table.insert(skills.problems, duplicate_problem(skill.dir, skill.name))
			end
		end
		for _, problem in ipairs(held.problems) do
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
		.. "\n\nA skill is a guide for one kind of work. When one fits the work in front of you, load it first: call `skill` itself with its name, and not from a script, so that all of it arrives. For a file it names under references/, pass that path as `reference` too. A message that starts with `/name` asks for that skill.\n"
	local included = 0
	local omitted = {}
	local overflowed = false
	local function add(skill)
		if overflowed then
			table.insert(omitted, skill.name)
			return
		end
		local candidate = text .. "\n- " .. skill.name .. ": " .. skill.description
		if included > 0 and #candidate > budget then
			overflowed = true
			table.insert(omitted, skill.name)
		else
			text = candidate
			included += 1
		end
	end
	-- The agent's own get the space first, then heiko's, which say how to
	-- make apps and programs. The person's can be many: the ones left over
	-- are named, and found by `search_skills`.
	for _, source in ipairs({ "agent", "heiko", "person" }) do
		for _, skill in ipairs(skills.found) do
			if skill.source == source then
				add(skill)
			end
		end
	end
	if #omitted > 0 then
		table.sort(omitted)
		text = heiko.text.trim_end(text)
			.. "\n\nAlso available (use `search_skills` for details): "
			.. table.concat(omitted, ", ")
			.. "."
	end
	return text
end

return scan
