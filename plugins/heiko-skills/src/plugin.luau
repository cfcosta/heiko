-- heiko-skills: instructions the agent loads when a task calls for them.
-- A skill is a folder in the person's skills folder (`~/.agents/skills`)
-- holding a `SKILL.md`: YAML frontmatter with a `name` and a
-- `description`, then the instructions. A run's instructions list each
-- skill by name and description; the model loads one with the `skill`
-- tool when a task fits it, and reads or runs the folder's other files
-- with the usual tools. heiko ships skills of its own, in this package and
-- those other plugins put in heiko's data folder; a skill of the person's
-- with the same name is offered instead.
local heiko = require("heiko")
local ui = heiko.ui
local cmd = heiko.cmd
local scan = require("scan")

-- What the model reads of the tool.
local DESCRIPTION = "Loads a skill: its instructions, from its SKILL.md, and the folder its other files are in. Load one when a task fits its description in the instructions' list, before starting."

-- The person's skills, and the folders of those heiko ships, as the host
-- has them.
local PERSONS = "skills"
local SHIPPED = { "package/skills", "data/skills" }

local function skills_of()
	local roots = heiko.await(cmd.files.roots())
	local shipped = {}
	for _, folder in ipairs(SHIPPED) do
		if roots[folder] then
			table.insert(shipped, roots[folder])
		end
	end
	return scan.all(roots[PERSONS], shipped)
end

-- The page's head: its title, how many skills there are, and the way
-- to open the folder they are read from.
local function header(skills)
	local actions = {}
	if skills.dir then
		table.insert(actions, ui.button("Open folder", "heiko.reveal", { path = skills.dir }, "plain"))
	end
	return ui.header("Skills", { meta = { ui.badge(tostring(#skills.found)) }, actions = actions })
end

-- A skill as a row: its name, and a pill when heiko comes with it;
-- what it is for; and how many files it has.
local function row(skill)
	local name = { ui.rich("**" .. skill.name .. "**") }
	if skill.builtin then
		table.insert(name, ui.pill("built in"))
	end
	local about = { ui.toned(skill.description, "neutral") }
	if #skill.ignored > 0 then
		table.insert(about, ui.toned("Ignores " .. table.concat(skill.ignored, ", "), "bad"))
	end
	return { ui.row(name), ui.stack(about), ui.num(heiko.count.plural(skill.files, "file")) }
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

local function list(skills)
	if #skills.found == 0 and #skills.problems == 0 then
		return ui.empty("No skills yet. A skill is a folder with a " .. scan.SKILL_FILE .. ".")
	end
	local rows = {}
	for _, skill in ipairs(skills.found) do
		table.insert(rows, row(skill))
	end
	for _, problem in ipairs(skills.problems) do
		table.insert(rows, problem_row(problem))
	end
	return ui.table({ "Skill", "What it is for", "Files" }, rows, { widths = { 2.2, 7, 1 } })
end

-- The folders that are no skill, as one item in the inbox (ADR 0075):
-- each by name with why the model is not offered it, and the way to its
-- folder, where the person fixes or removes it. It waits while any
-- such folder is there, in every project: skills are the app's.
local function inbox(problems)
	if #problems == 0 then
		return nil
	end
	local rows = {}
	for _, problem in ipairs(problems) do
		table.insert(rows, {
			ui.mono(string.match(problem.dir, "([^/]+)$") or problem.dir),
			ui.stack({ ui.text(problem.reason), ui.mono(problem.dir) }),
			ui.button("Open folder", "heiko.reveal", { path = problem.dir }, "plain", nil, "small"),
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

return heiko.plugin({
	uses = { files = { PERSONS, "package/skills", "data/skills" } },
	nav = { label = "Skills", icon = "skill" },

	-- Lists the skills in the run's instructions, as the folders hold them
	-- as it starts: a skill added meanwhile is listed the next time.
	start = function(_, model)
		local skills = skills_of()
		local listed = {}
		local catalog = {}
		for _, skill in ipairs(skills.found) do
			listed[skill.name] = { dir = skill.dir, description = skill.description }
			table.insert(catalog, { name = skill.name, description = skill.description })
		end
		model.skills = listed
		model.catalog = array(catalog)
		model.order = array({})
		for _, skill in ipairs(skills.found) do
			table.insert(model.order, skill.name)
		end
		local section = scan.section(skills)
		if section == nil then
			return nil
		end
		return heiko.start({ instructions = section })
	end,

	tools = {
		[scan.TOOL] = {
			kind = "look",
			description = DESCRIPTION,
			parameters = {
				type = "object",
				properties = {
					name = { type = "string", description = "The skill's name, as the list gives it." },
				},
				required = { "name" },
				additionalProperties = false,
			},
			subject = "name",
			-- A listed skill's instructions, as its SKILL.md has them now.
			call = function(args, model)
				local name = tostring(args.name or "")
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
				local file = skill.dir .. "/" .. scan.SKILL_FILE
				local front = heiko.await(cmd.files.frontmatter(file))
				local body = heiko.values.opt(front.body)
				if body == nil then
					body = heiko.await(cmd.files.read(file))
				end
				local instructions = heiko.text.trim(body)
				return heiko.reply(
					"Skill " .. name .. ". Its folder, where the files it names are: " .. skill.dir .. "\n\n" .. instructions,
					{ name = name, instructions = instructions }
				)
			end,
			-- Which skill, and how long it is; a click opens what the model
			-- read: its instructions as written.
			step = function(input)
				local loaded = input.result
				local lines = #heiko.text.lines(loaded.instructions or "")
				return {
					subject = loaded.name,
					receipt = { ui.receipt.count(lines, "line") },
					body = ui.form.code("markdown", loaded.instructions),
				}
			end,
		},
		[scan.SEARCH_TOOL] = {
			kind = "look",
			description = "Searches installed skills by name and description. Use when the instructions list additional skills by name only.",
			parameters = {
				type = "object",
				properties = {
					query = {
						type = "string",
						description = "Words or skill name to match against skill names and descriptions.",
					},
					limit = {
						type = "integer",
						minimum = 1,
						maximum = 50,
						description = "Maximum matches to return (default 8).",
					},
				},
				required = { "query" },
				additionalProperties = false,
			},
			subject = "query",
			call = function(args, model)
				local query = tostring(args.query or "")
				local limit = heiko.values.opt(args.limit)
				if limit ~= nil and (type(limit) ~= "number" or limit < 1 or limit > 50 or math.floor(limit) ~= limit) then
					error("limit must be an integer between 1 and 50", 0)
				end
				local catalog = model.catalog or array({})
				local matches = scan.search(catalog, query, limit)
				local lines = {}
				for _, item in ipairs(matches) do
					table.insert(lines, "- " .. item.name .. ": " .. item.description)
				end
				local summary = #lines > 0 and table.concat(lines, "\n") or "No matching skills."
				return heiko.reply(summary, {
					query = query,
					matches = matches,
					total = #catalog,
				})
			end,
			step = function(input)
				local result = input.result
				local matches = result.matches or {}
				return {
					subject = tostring(result.query or ""),
					receipt = { ui.receipt.count(#matches, "skill") },
				}
			end,
		},
	},

	-- What the folders hold, for the sidebar, the page and the commands:
	-- how many skills, and the folders that are not one as an item in
	-- the inbox.
	app = function()
		local skills = skills_of()
		return {
			skills = skills,
			nav = { detail = heiko.count.plural(#skills.found, "skill") },
			inbox = inbox(skills.problems),
		}
	end,

	-- The screen: its header, where the skills are read from, then the
	-- skills and the folders that are not.
	page = function(app)
		local pieces = { header(app.skills) }
		if app.skills.dir then
			table.insert(pieces, ui.toned(app.skills.dir, "neutral", true))
		end
		table.insert(pieces, list(app.skills))
		return ui.stack(pieces)
	end,

	-- Each skill but the principles as `/name` in the composer's menu,
	-- with what to do after it; sending it asks the model to load the
	-- skill first. A principle still loads when a message names it.
	commands = {
		list = function(app)
			local listed = {}
			for _, skill in ipairs(app.skills.found) do
				if string.sub(skill.name, 1, #scan.PRINCIPLE) ~= scan.PRINCIPLE then
					listed[skill.name] = { description = skill.description, args = "what to do", icon = "skill" }
				end
			end
			return listed
		end,
		run = function(name, text)
			heiko.give(heiko.cmd.interface("send", { text = text == "" and ("/" .. name) or ("/" .. name .. " " .. text) }))
		end,
	},
})
