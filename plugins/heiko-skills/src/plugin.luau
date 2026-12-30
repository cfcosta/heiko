-- heiko-skills: instructions the agent loads when a task calls for them.
-- The host provides the current owner’s skills and the shared library.
-- A local skill shadows the entire bundled folder, including references.
local heiko = require("heiko")
local ui = heiko.ui
local cmd = heiko.cmd
local scan = require("scan")

local DESCRIPTION = "Load a listed skill by name before using it. For a Markdown file it names under references/, call again with the same name and the relative reference path."

-- The host selects the owner's folder before the scan.
local OWNED = "skills"
local SHIPPED = { "package/skills", "data/skills" }
local SKILLS_SEARCH = heiko.search.namespace("skills")

local function skills_of()
	local roots = heiko.await(cmd.files.roots())
	local shipped = {}
	for _, folder in ipairs(SHIPPED) do
		if roots[folder] then
			table.insert(shipped, roots[folder])
		end
	end
	return scan.all(roots[OWNED], shipped)
end

-- A run indexes only what this owner can read, including any overrides.
local function index_skills(skills, bodies)
	local docs = {}
	for _, skill in ipairs(skills.found) do
		table.insert(docs, {
			id = skill.name,
			fields = {
				name = skill.name,
				description = skill.description,
				path = skill.dir .. "/" .. scan.SKILL_FILE,
				body = (bodies and bodies[skill.name]) or "",
			},
		})
	end
	SKILLS_SEARCH.reindex(docs)
end

local function load_into_model(model)
	local skills, bodies = skills_of()
	local listed = {}
	local order = {}
	for _, skill in ipairs(skills.found) do
		listed[skill.name] = { dir = skill.dir, description = skill.description }
		table.insert(order, skill.name)
	end
	model.skills = listed
	model.order = array(order)
	index_skills(skills, bodies)
	return skills
end

-- The page's head: its title, how many skills there are, and the way
-- to open the folder they are read from.
local function header(skills, private)
	local actions = {}
	if skills.dir and not private then
		table.insert(actions, ui.button("Open folder", "heiko.reveal", { path = skills.dir }, "plain"))
	end
	return ui.header("Skills", { meta = { ui.badge(tostring(#skills.found)) }, actions = actions })
end

-- A skill as a row: its name, and a pill when heiko comes with it;
-- what it is for; and how many files it has.
local function row(skill, private)
	local name = { ui.rich("**" .. skill.name .. "**") }
	if skill.builtin and not private then
		table.insert(name, ui.pill("built in"))
	end
	local about = { ui.toned(skill.description, "neutral") }
	if #skill.ignored > 0 then
		table.insert(about, ui.toned("Ignores " .. table.concat(skill.ignored, ", "), "bad"))
	end
	local detail = if private then ui.pill(if skill.builtin then "built in" else "private")
		else ui.num(heiko.count.plural(skill.files, "file"))
	return { ui.row(name), ui.stack(about), detail }
end

-- A folder that is no skill: its name, why, and that the model is not
-- offered it.
local function problem_row(problem)
	return {
		ui.toned(string.match(problem.dir, "([^/]+)$") or problem.dir, "bad", true),
		ui.stack({ ui.text(problem.reason), ui.mono(problem.dir) }),
		ui.status("stopped", nil, "not offered"),
	}
end

local function list(skills, private)
	if #skills.found == 0 and #skills.problems == 0 then
		return ui.empty("No skills yet. A skill is a folder with a " .. scan.SKILL_FILE .. ".")
	end
	local rows = {}
	for _, skill in ipairs(skills.found) do
		table.insert(rows, row(skill, private))
	end
	for _, problem in ipairs(skills.problems) do
		table.insert(rows, problem_row(problem))
	end
	return ui.table({ "Skill", "What it is for", if private then "Source" else "Files" }, rows, { widths = { 2.2, 7, 1 } })
end

-- The folders that are no skill, as one item in the inbox (ADR 0075):
-- each by name with why the model is not offered it, and the way to its
-- folder, where the person fixes or removes it. It waits while any
-- such folder is there, in the workspace where it was found.
local function inbox(problems, private)
	if #problems == 0 then
		return nil
	end
	local rows = {}
	for _, problem in ipairs(problems) do
		table.insert(rows, {
			ui.mono(string.match(problem.dir, "([^/]+)$") or problem.dir),
			ui.stack({ ui.text(problem.reason), ui.mono(problem.dir) }),
			if private then ui.status("stopped", nil, "not offered")
				else ui.button("Open folder", "heiko.reveal", { path = problem.dir }, "plain", nil, "small"),
		})
	end
	return {
		{
			id = "not-skills",
			icon = "skill",
			title = "Skills",
			line = #problems == 1 and "1 folder is not a skill" or (#problems .. " folders are not skills"),
			detail = ui.table({}, rows, { widths = { 2, 7, 1.5 } }),
		},
	}
end

local function listed_skill(model, name)
	local skill = (model.skills or {})[name]
	if skill == nil then
		error(
			"There is no skill "
				.. scan.quoted(name)
				.. ". The skills are: "
				.. table.concat(model.order or {}, ", ")
				.. ".",
			0
		)
	end
	return skill
end

local function instructions(args, model)
	local name = args.name
	local dir = listed_skill(model, name).dir
	local reference = heiko.values.opt(args.reference)
	local title, body
	if reference then
		local file = reference:match("^references/([%w_/-]+%.md)$")
		if not file or string.find(reference, "//", 1, true) then
			error("Use a Markdown path such as references/guide.md", 0)
		end
		body = heiko.await(cmd.files.read(dir .. "/references/" .. file))
		title = name .. " · " .. reference
	else
		local file = dir .. "/" .. scan.SKILL_FILE
		local front = heiko.await(cmd.files.frontmatter(file))
		body = heiko.values.opt(front.body) or heiko.await(cmd.files.read(file))
		title = "Skill " .. name .. " (" .. dir .. ")"
	end
	local text = heiko.text.trim(body)
	return heiko.reply(title .. "\n\n" .. text, { name = name, reference = reference, instructions = text })
end

-- Give Codemode a copy it can adapt without needing a checkout.
local function example(args, model)
	local skill = listed_skill(model, args.name)
	local wrong = scan.check_name(args.example)
	if wrong then
		error(wrong, 0)
	end
	local root = skill.dir .. "/examples/" .. args.example
	local files, count, bytes = {}, 0, 0
	local function read(entry, prefix)
		if entry.dir or not entry.name:match("^[%w_%-]+%.luau$") then return end
		local path = prefix .. entry.name
		local source = heiko.await(cmd.files.read(root .. "/" .. path))
		count += 1
		bytes += #path + #source
		if count > 32 or bytes > 256 * 1024 then
			error("An example can contain up to 32 modules and 256 KiB", 0)
		end
		files[path] = source
	end

	for _, entry in ipairs(heiko.await(cmd.files.list(root))) do
		if entry.dir and (entry.name == "programs" or entry.name == "tests") then
			for _, module in ipairs(heiko.await(cmd.files.list(root .. "/" .. entry.name))) do
				read(module, entry.name .. "/")
			end
		else
			read(entry, "")
		end
	end
	if not (files["app.luau"] or files["agent.luau"]) then
		error("No app.luau or agent.luau in example " .. args.example, 0)
	end
	return { files = files }
end

local function page(skills, private)
	local pieces = { header(skills, private) }
	if skills.dir and not private then
		table.insert(pieces, ui.details({ { "Folder", ui.mono(skills.dir) } }))
	end
	if #skills.problems > 0 then
		local count = heiko.count.plural(#skills.problems, "folder")
		table.insert(
			pieces,
			ui.alert("warn", count .. " could not be loaded as a skill and will not be offered to the model.", "Invalid skill folders")
		)
	end
	if #pieces > 1 then
		table.insert(pieces, ui.rule())
	end
	table.insert(pieces, list(skills, private))
	return ui.stack(pieces)
end

local function commands(skills)
	local listed = {}
	for _, skill in ipairs(skills.found) do
		listed[skill.name] = skill.description
	end
	return listed
end

return heiko.plugin({
	uses = { files = { OWNED, "package/skills", "data/skills" }, search = true },
	owner_nav = { label = "Skills", icon = "skill", page = "library" },

	-- Lists the skills in the run's instructions, as the folders hold them
	-- as it starts: a skill added meanwhile is listed the next time.
	start = function(_, model)
		local skills = load_into_model(model)
		local section = scan.section(skills)
		if section == nil then
			return nil
		end
		return heiko.start({ instructions = section })
	end,

	tools = {
		skill = {
			kind = "look",
			description = DESCRIPTION,
			parameters = {
				type = "object",
				properties = {
					name = { type = "string", description = "The listed skill name." },
					reference = { type = "string", description = "Optional Markdown path such as references/guide.md." },
				},
				required = { "name" },
				additionalProperties = false,
			},
			output_schema = {
				type = "object",
				properties = {
					name = { type = "string" },
					reference = { type = "string" },
					instructions = { type = "string" },
				},
				required = { "name", "instructions" },
				additionalProperties = false,
			},
			subject = "name",
			call = instructions,
			-- Which skill, and how long it is; a click opens what the model
			-- read: its instructions as written.
			step = function(input)
				local loaded = input.result
				local lines = #heiko.text.lines(loaded.instructions or "")
				return {
					subject = if loaded.reference then loaded.name .. " · " .. loaded.reference else loaded.name,
					receipt = { ui.receipt.count(lines, "line") },
					body = ui.form.code("markdown", loaded.instructions),
				}
			end,
		},
		skill_example = {
			kind = "look",
			subject = "example",
			description = "Load the Luau modules and tests of a named example from a listed skill. Use in Codemode to adapt the files before publishing an app or program.",
			parameters = {
				type = "object",
				properties = {
					name = { type = "string", description = "The skill name." },
					example = { type = "string", description = "An example name given by the skill." },
				},
				required = { "name", "example" },
				additionalProperties = false,
			},
			output_schema = {
				type = "object",
				properties = { files = { type = "object", additionalProperties = { type = "string" } } },
				required = { "files" },
				additionalProperties = false,
			},
			call = example,
		},
		search_skills = {
			kind = "search",
			description = "Searches available skills by keyword or phrase using BM25 full-text search across skill names, descriptions, and instructions.",
			parameters = {
				type = "object",
				properties = {
					query = { type = "string", description = "Keywords or phrase to search for." },
					limit = { type = "integer", description = "Maximum number of matching skills to return (default 5)." },
				},
				required = { "query" },
				additionalProperties = false,
			},
			subject = "query",
			call = function(args, model)
				if model.skills == nil then
					load_into_model(model)
				end
				local query = tostring(args.query or "")
				local limit = heiko.values.opt(args.limit)
				limit = (type(limit) == "number" and limit > 0) and math.min(math.floor(limit), 50) or 5
				local hits = SKILLS_SEARCH.query(query, { limit = limit })
				local results = array({})
				for _, hit in ipairs(hits) do
					local skill = (model.skills or {})[hit.id]
					if skill ~= nil then
						local item = {
							name = hit.id,
							description = skill.description,
							path = skill.dir .. "/" .. scan.SKILL_FILE,
							score = hit.score,
						}
						if hit.snippet ~= nil and hit.snippet ~= "" then
							item.snippet = hit.snippet
						end
						table.insert(results, item)
					end
				end
				return { skills = results }
			end,
			step = function(input)
				local found = (input.result and input.result.skills) or {}
				if #found == 0 then
					return { receipt = { ui.receipt.measure("no skills") } }
				end
				local rows = {}
				for _, item in ipairs(found) do
					table.insert(rows, { item.name, item.description or "" })
				end
				return {
					receipt = { ui.receipt.count(#found, "skill") },
					body = ui.form.tree(ui.table({ "Skill", "What it is for" }, rows), { folds = true }),
				}
			end,
		},
	},

	-- What the folders hold, for the sidebar, the page and the commands:
	-- how many skills, and the folders that are not one as an item in
	-- the inbox.
	app = function()
		local skills = skills_of()
		for _, skill in ipairs(skills.found) do
			skill.files = scan.count_files(skill.dir)
		end
		return {
			skills = skills,
			nav = { detail = heiko.count.plural(#skills.found, "skill") },
			inbox = inbox(skills.problems),
		}
	end,

	page = function(app)
		return page(app.skills, false)
	end,

	-- Named workspaces send only the picker labels and sidebar metadata.
	-- The full list is drawn on demand, never with a host folder action.
	owner_data = function(_, _, env)
		if env.owner.id == "personal" then return {} end
		local skills = skills_of()
		return {
			commands = commands(skills),
			nav = { detail = heiko.count.plural(#skills.found, "skill") },
			inbox = inbox(skills.problems, true),
		}
	end,

	pages = {
		library = function()
			return page(skills_of(), true)
		end,
	},

	-- A slash command requests the matching skill in this owner's session.
	commands = {
		list = function(app)
			local listed = {}
			for name, description in commands(app.skills) do
				listed[name] = { description = description, args = "what to do", icon = "skill" }
			end
			return listed
		end,
		run = function(name, text)
			heiko.give(heiko.cmd.interface("send", { text = text == "" and ("/" .. name) or ("/" .. name .. " " .. text) }))
		end,
	},
})
