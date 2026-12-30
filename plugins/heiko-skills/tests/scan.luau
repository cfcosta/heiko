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
	-- The row counts the skills; the four that are none wait in the inbox.
	t.equal(app.nav, { detail = "1 skill" })
	t.equal(#app.inbox, 1)
	t.equal(app.inbox[1].line, "4 folders are not skills")
end)

t.case("a skill of the person's is offered over one heiko ships", function()
	local r = t.run({
		files = {
			["/mine/tdd/SKILL.md"] = skill("tdd", "Mine"),
			["/shipped/tdd/SKILL.md"] = skill("tdd", "Shipped"),
			["/shipped/architect/SKILL.md"] = skill("architect", "Shipped too"),
		},
		roots = { skills = "/mine", ["package/skills"] = "/shipped" },
	})
	local skills = r:app().skills
	local names = {}
	for _, found in ipairs(skills.found) do
		table.insert(names, found.name .. ":" .. found.description .. ":" .. tostring(found.builtin))
	end
	t.equal(names, { "architect:Shipped too:true", "tdd:Mine:false" })
end)

t.case("the instructions list each skill by name without exposing host paths", function()
	local section = scan.section({
		found = {
			{ name = "playbook-feature", dir = "/s/playbook-feature", description = "Ship a feature" },
			{ name = "principle-small", dir = "/s/principle-small", description = "Keep it small" },
			{ name = "tdd", dir = "/s/tdd", description = "Test first" },
		},
	})
	t.starts_with(section, "# Skills\n\n")
	t.contains(section, "relative path as `reference`", section)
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
			{ name = "alpha", dir = "/s/alpha", description = string.rep("a", 120) },
			{ name = "beta", dir = "/s/beta", description = string.rep("b", 120) },
			{ name = "gamma", dir = "/s/gamma", description = "Deploy gamma service safely" },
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

t.case("the person's skills appear before built-in skills under a tight budget", function()
	local section = scan.section({
		found = {
			{ name = "alpha", dir = "/shipped/alpha", description = string.rep("a", 160), builtin = true },
			{ name = "zebra", dir = "/mine/zebra", description = "My own skill", builtin = false },
		},
	}, 320)
	t.contains(section, "- zebra: My own skill", section)
	t.equal(string.find(section, "- alpha:", 1, true), nil, section)
	t.contains(
		section,
		"Also available (use `search_skills` for details): alpha.",
		section
	)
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
		})
	end
	local section = scan.section({ found = found }, budget)
	t.equal(section ~= nil, true)
	for _, item in ipairs(found) do
		local full = string.find(section, "\n- " .. item.name .. ": ", 1, true) ~= nil
		local footer = string.find(section, "Also available", 1, true) ~= nil
			and string.find(section, item.name, (string.find(section, "Also available", 1, true)), true) ~= nil
		t.equal(full ~= footer, true, item.name .. " in:\n" .. section)
	end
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
