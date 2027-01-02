-- Reading skills folders: what makes a folder a skill, and why one is
-- not; the person's skills over those heiko ships; and the list a run's
-- instructions get.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local scan = require("scan")

local function skill(name, description, rest)
	return "---\nname: " .. name .. "\ndescription: " .. description .. "\n" .. (rest or "") .. "---\n\nDo it.\n"
end

t.case("a folder with a SKILL.md and a description is a skill", function()
	local r = t.run({
		files = {
			["/s/release-notes/SKILL.md"] = skill("release-notes", "Writes release notes", "allowed-tools: Bash\n"),
			["/s/release-notes/scripts/tags.sh"] = "git tag",
			["/s/empty/SKILL.md"] = "---\nname: empty\n---\n",
			["/s/.hidden/SKILL.md"] = skill("hidden", "x"),
			["/s/plain/SKILL.md"] = "no frontmatter",
			["/s/Bad/SKILL.md"] = skill("Bad", "x"),
			["/s/twin/SKILL.md"] = skill("release-notes", "again"),
		},
		roots = { skills = "/s" },
	})
	local app = r:app()
	local skills = app.skills
	t.equal(#skills.found, 1)
	local found = skills.found[1]
	t.equal(found.name, "release-notes")
	t.equal(found.description, "Writes release notes")
	t.equal(found.files, 2)
	t.equal(found.ignored, { "allowed-tools" })
	local reasons = {}
	for _, problem in ipairs(skills.problems) do
		reasons[string.match(problem.dir, "([^/]+)$")] = problem.reason
	end
	t.equal(reasons.empty, "SKILL.md has no description in its frontmatter; the model picks skills by their description")
	t.equal(reasons.plain, "SKILL.md does not start with frontmatter (---)")
	t.equal(reasons.Bad, 'its name, "Bad", is not lower-case letters, digits and hyphens, up to 64')
	t.equal(reasons.twin, "another skill is named release-notes; this one is not offered")
	t.equal(reasons[".hidden"], nil)
	-- The row counts the skills, not the four that are none.
	t.equal(app.nav, { detail = "1 skill" })
end)

t.case("an agent's skill is offered over the person's, and theirs over heiko's", function()
	local r = t.run({
		files = {
			["/own/tdd/SKILL.md"] = skill("tdd", "Own"),
			["/mine/tdd/SKILL.md"] = skill("tdd", "Mine"),
			["/mine/how/SKILL.md"] = skill("how", "Mine too"),
			["/shipped/tdd/SKILL.md"] = skill("tdd", "Shipped"),
			["/shipped/how/SKILL.md"] = skill("how", "Shipped"),
			["/shipped/architect/SKILL.md"] = skill("architect", "Shipped too"),
		},
		roots = { skills = "/own", ["shared-skills"] = "/mine", ["package/skills"] = "/shipped" },
	})
	local skills = r:app().skills
	local names = {}
	for _, found in ipairs(skills.found) do
		table.insert(names, found.name .. ":" .. found.description .. ":" .. found.source)
	end
	t.equal(names, { "architect:Shipped too:heiko", "how:Mine too:person", "tdd:Own:agent" })
	t.equal(#skills.problems, 0)
end)

t.property("each name is offered once, from the first folder that has it", function(draw)
	local folders = { { root = "skills", source = "agent" }, { root = "shared-skills", source = "person" }, { root = "package/skills", source = "heiko" } }
	local files, roots, first = {}, {}, {}
	for _, folder in ipairs(folders) do
		if draw(g.booleans()) then
			roots[folder.root] = "/" .. folder.source
			for name in pairs(draw(g.dicts(g.sampled_from({ "a", "b", "c", "d" }), g.booleans(), { max = 4 }))) do
				files["/" .. folder.source .. "/" .. name .. "/SKILL.md"] = skill(name, "From " .. folder.source)
				first[name] = first[name] or folder.source
			end
		end
	end
	local skills = t.run({ files = files, roots = roots }):app().skills
	local found = {}
	for _, held in ipairs(skills.found) do
		t.equal(found[held.name], nil, "offered once")
		t.equal(held.description, "From " .. held.source)
		found[held.name] = held.source
	end
	t.equal(found, first)
	t.equal(#skills.problems, 0)
end)

t.case("the instructions list each skill by name without exposing host paths", function()
	local section = scan.section({
		found = {
			{ name = "playbook-feature", dir = "/s/playbook-feature", source = "agent", description = "Ship a feature" },
			{ name = "principle-small", dir = "/s/principle-small", source = "agent", description = "Keep it small" },
			{ name = "tdd", dir = "/s/tdd", source = "agent", description = "Test first" },
		},
	})
	t.starts_with(section, "# Skills\n\n")
	t.contains(section, "as `reference`", section)
	t.contains(section, "not from a script", section)
	t.equal(string.find(section, "/s/", 1, true), nil)
	t.contains(section, "\n- playbook-feature: Ship a feature", section)
	t.contains(section, "\n- principle-small: Keep it small", section)
	t.ends_with(section, "\n- tdd: Test first")
	t.equal(string.find(section, "## Principles", 1, true), nil, section)
	t.equal(string.find(section, "## Playbooks", 1, true), nil, section)
	t.equal(scan.section({ found = {} }), nil)
end)

t.case("skills past the section budget appear by name in the overflow footer", function()
	local section = scan.section({
		found = {
			{ name = "alpha", dir = "/s/alpha", source = "agent", description = string.rep("a", 120) },
			{ name = "beta", dir = "/s/beta", source = "agent", description = string.rep("b", 120) },
			{ name = "gamma", dir = "/s/gamma", source = "agent", description = "Deploy gamma service safely" },
		},
	}, 400)
	t.contains(section, "- alpha: ", section)
	t.equal(string.find(section, "- beta:", 1, true), nil, section)
	t.equal(string.find(section, "- gamma:", 1, true), nil, section)
	t.contains(
		section,
		"Also available (use `search_skills` for details): beta, gamma.",
		section
	)
end)

t.case("many of the person's skills never push out heiko's or the agent's", function()
	local found = {
		{ name = "heiko-apps", dir = "/shipped/heiko-apps", description = "Make an app", source = "heiko" },
		{ name = "zebra", dir = "/own/zebra", description = "My own skill", source = "agent" },
	}
	for i = 1, 76 do
		local name = string.format("a-%02d", i)
		table.insert(found, 1, { name = name, dir = "/mine/" .. name, description = string.rep("a", 270), source = "person" })
	end
	local section = scan.section({ found = found })
	t.contains(section, "\n- zebra: My own skill\n- heiko-apps: Make an app\n- a-", section)
	t.contains(section, "Also available (use `search_skills` for details): a-", section)
	t.equal(#section < scan.SECTION_BUDGET_CHARS + 76 * #"a-01, " + 80, true, tostring(#section))
end)

t.case("scanning more than 64 skills batches heiko.all calls cleanly", function()
	local files = {}
	for i = 1, 70 do
		local name = string.format("skill-%03d", i)
		files["/many/" .. name .. "/SKILL.md"] = skill(name, "Skill number " .. tostring(i))
	end
	local r = t.run({
		files = files,
		roots = { skills = "/many" },
	})
	local app = r:app()
	t.equal(#app.skills.found, 70)
	t.equal(app.nav, { detail = "70 skills" })
	t.equal(app.skills.found[1].files, 1)
	t.equal(app.skills.found[70].files, 1)
end)

t.property("every skill is either listed in full or named in the overflow footer", function(draw)
	local count = draw(g.integers({ min = 1, max = 12 }))
	local budget = draw(g.integers({ min = 100, max = 1600 }))
	local found = {}
	for i = 1, count do
		local name = string.format("skill-%02d", i)
		table.insert(found, {
			name = name,
			dir = "/s/" .. name,
			description = draw(g.from_regex("[a-z ]{10,80}")),
			source = draw(g.sampled_from(scan.SOURCES)),
		})
	end
	local section = scan.section({ found = found }, budget)
	t.equal(section ~= nil, true)
	local listed = {}
	for _, item in ipairs(found) do
		local full = string.find(section, "\n- " .. item.name .. ": ", 1, true) ~= nil
		local footer = string.find(section, "Also available", 1, true) ~= nil
			and string.find(section, item.name, (string.find(section, "Also available", 1, true)), true) ~= nil
		t.equal(full ~= footer, true, item.name .. " in:\n" .. section)
		listed[item.source .. tostring(full)] = true
	end
	-- One of the person's takes no space from heiko's, nor heiko's from the
	-- agent's own.
	t.equal(listed.persontrue and (listed.heikofalse or listed.agentfalse), nil, section)
	t.equal(listed.heikotrue and listed.agentfalse, nil, section)
end)

t.property("a description is one line, its white space one space, at most 1024 characters", function(draw)
	local text = draw(g.text({ max = 1200 }))
	local line = scan.one_line(text)
	t.equal(string.find(line, "[\n\t\r]") == nil, true, "one line")
	t.equal(string.find(line, "  ") == nil, true, "single spaces")
	t.equal(utf8.len(line) <= scan.DESCRIPTION_LIMIT + 1, true, "cut")
end)

t.property("a name is a skill's when it is lower-case words of letters and digits", function(draw)
	local name = draw(g.from_regex("[a-z0-9]{1,8}(-[a-z0-9]{1,8}){0,3}"))
	t.equal(scan.check_name(name), nil)
	t.equal(scan.check_name(name .. "-") ~= nil, true)
	t.equal(scan.check_name(string.upper(name) .. "X") ~= nil, true)
end)

t.case("deep directory trees stop at MAX_DEPTH without looping", function()
	local files = { ["/s/deep/SKILL.md"] = skill("deep", "Deeply nested") }
	local dir = "/s/deep"
	for i = 1, scan.MAX_DEPTH + 4 do
		dir ..= "/d" .. i
		files[dir .. "/file.txt"] = "x"
	end
	local r = t.run({ files = files, roots = { skills = "/s" } })
	local found = r:app().skills.found
	t.equal(#found, 1)
	-- Counts SKILL.md plus files up to depth MAX_DEPTH, skipping deeper levels.
	t.equal(found[1].files, 1 + scan.MAX_DEPTH)
end)
