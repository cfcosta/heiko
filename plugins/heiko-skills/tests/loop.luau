-- heiko-skills in a real run: the instructions list the person's skills,
-- and the tool gives the model one's instructions and its folder, or
-- says which skills there are when asked for one that is not.
local heiko = require("heiko")
local t = heiko.test

local SKILLS = {
	["release-notes/SKILL.md"] = "---\nname: release-notes\ndescription: Writes release notes between two tags\n---\n\nGroup the commits by kind.\n",
	["code-review/SKILL.md"] = "---\nname: code-review\ndescription: Reviews the diff\n---\n\nLook for bugs.\n",
}

t.loop("the model loads a listed skill", {
	skills = SKILLS,
	model = {
		{ tool = "skill", args = { name = "release-notes" } },
		{ text = "Grouped." },
	},
}, function(run)
	-- The instructions list both, and keep the skills' own text out.
	local instructions = run.requests[1].instructions
	t.contains(instructions, "# Skills", instructions)
	t.contains(instructions, "- code-review (")
	t.contains(instructions, "/skills/code-review/SKILL.md): Reviews the diff")
	t.contains(instructions, "- release-notes (")
	t.contains(instructions, "/skills/release-notes/SKILL.md): Writes release notes between two tags")
	t.equal(string.find(instructions, "Group the commits", 1, true), nil)
	-- The call gives its instructions, without the frontmatter, and its
	-- folder, for the files it names.
	t.equal(#run.results, 1)
	local result = run.results[1]
	t.equal(result.error, false, result.text)
	t.contains(result.text, "Group the commits by kind.")
	t.equal(string.find(result.text, "description:", 1, true), nil)
	t.contains(result.text, "/skills/release-notes\n\n", result.text)
end)

t.loop("an unknown skill names the ones there are", {
	skills = SKILLS,
	model = {
		-- A name like a path does not reach outside the folder.
		{ tool = "skill", args = { name = "../code-review" } },
		{ text = "Sorry." },
	},
}, function(run)
	t.equal(#run.results, 1)
	local result = run.results[1]
	t.equal(result.error, true)
	t.contains(result.text, 'no skill "../code-review"', result.text)
	t.contains(result.text, "The skills are: ", result.text)
	t.contains(result.text, "code-review, ", result.text)
	t.contains(result.text, "release-notes", result.text)
end)
