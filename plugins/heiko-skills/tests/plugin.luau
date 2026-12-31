-- heiko-skills in a run: the list in the instructions, the tool loading a
-- skill and its step; and outside one, the page, the sidebar's count and
-- the commands an agent's sessions offer.
local heiko = require("heiko")
local t = heiko.test

local FILES = {
	["/mine/release-notes/SKILL.md"] = {
		text = "---\nname: release-notes\ndescription: Writes release notes\n---\n\n  Group the commits by kind.\n",
	},
	["/mine/release-notes/scripts/tags.sh"] = "git tag",
	["/shipped/principle-small/SKILL.md"] = "---\nname: principle-small\ndescription: Keep it small\n---\nSmall.\n",
}
local ROOTS = { skills = "/mine", ["package/skills"] = "/shipped" }

local function run()
	return t.run({ files = FILES, roots = ROOTS })
end

t.case("a run lists the skills and loads one by name", function()
	local r = run()
	local plan = r:start({})
	t.contains(plan.instructions, "- principle-small: Keep it small")
	t.contains(plan.instructions, "- release-notes: Writes release notes")
	t.equal(string.find(plan.instructions, "## Principles", 1, true), nil)
	local text, loaded = r:tool("skill", { name = "release-notes" }, "c1")
	t.equal(
		text,
		"Skill release-notes (/mine/release-notes)\n\nGroup the commits by kind."
	)
	local ok, why = pcall(r.tool, r, "skill", { name = "nope" })
	t.equal(ok, false)
	t.equal(why, 'There is no skill "nope". The skills are: principle-small, release-notes.')
	t.equal(r:step("skill", { name = "release-notes" }, loaded), {
		subject = "release-notes",
		receipt = { heiko.ui.receipt.count(1, "line") },
		body = heiko.ui.form.code("markdown", "Group the commits by kind."),
	})
end)

t.case("the page shows each skill, and the folder's button reveals it", function()
	local roots = { ["shared-skills"] = "/mine", ["package/skills"] = "/shipped" }
	local r = t.run({ files = FILES, roots = roots })
	local app = r:app()
	t.equal(app.nav, { detail = "2 skills" })
	local page = r:app_page(app)
	local text = json.encode(page)
	t.contains(text, '"text":"built in"', text)
	t.contains(text, "1 file", text)
	t.contains(text, "2 files", text)
	t.contains(text, '"action":"heiko.reveal"', text)
	t.equal(t.ui.find(page, "mono")[1].text, "/mine")
	-- Broken skill folders surface a warning alert on the page.
	local broken = table.clone(FILES)
	broken["/mine/not-a-skill/SKILL.md"] = "no frontmatter"
	local rb = t.run({ files = broken, roots = roots })
	local alerts = t.ui.find(rb:app_page(rb:app()), "alert")
	t.equal(#alerts, 1)
	t.equal(alerts[1].tone, "warn")
	t.contains(alerts[1].text, "1 folder")
end)

t.case("a workspace lists commands without exposing instructions or folder actions", function()
	local r = t.run({ owner = "milo", files = FILES, roots = ROOTS })
	local kept = r:owner_data()
	t.equal(kept.commands, {
		["principle-small"] = "Keep it small",
		["release-notes"] = "Writes release notes",
	})
	t.equal(kept.nav, { detail = "2 skills" })
	t.equal(string.find(json.encode(kept), "Group the commits", 1, true), nil)
	local page = json.encode(r:page("library", {}))
	t.contains(page, "release-notes")
	t.contains(page, "private")
	t.contains(page, "principle-small")
	t.equal(string.find(page, "heiko.reveal", 1, true), nil)
end)

t.case("an agent has the person's skills beside its own", function()
	local files = table.clone(FILES)
	files["/home/me/.agents/skills/humanizer/SKILL.md"] = "---\ndescription: Edits prose\n---\nCut the filler."
	files["/home/me/.agents/skills/release-notes/SKILL.md"] = "---\ndescription: The person's notes\n---\nNot this one."
	local roots = table.clone(ROOTS)
	roots["shared-skills"] = "/home/me/.agents/skills"
	local r = t.run({ owner = "milo", files = files, roots = roots })
	local listed = r:start({}).instructions
	t.contains(listed, "- humanizer: Edits prose")
	t.contains(listed, "- release-notes: Writes release notes")
	local _, loaded = r:tool("skill", { name = "humanizer" })
	t.equal(loaded.instructions, "Cut the filler.")
	-- Its own skill of the same name is the one it loads.
	local _, own = r:tool("skill", { name = "release-notes" })
	t.equal(own.instructions, "Group the commits by kind.")
	t.equal(#r:tool("search_skills", { query = "filler" }).skills, 1)
	t.equal(r:owner_data().commands.humanizer, "Edits prose")
	local pills = {}
	for _, pill in ipairs(t.ui.find(r:page("library", {}), "pill")) do
		table.insert(pills, pill.text)
	end
	t.equal(pills, { "shared", "built in", "private" })
end)

t.case("references stay under the listed skill and respect overrides", function()
	local files = table.clone(FILES)
	local ref = "references/format/README.md"
	files["/mine/release-notes/" .. ref] = "# Local format"
	files["/shipped/release-notes/SKILL.md"] = "---\ndescription: Fallback\n---\nShipped"
	files["/shipped/release-notes/" .. ref] = "Overridden"
	files["/shipped/release-notes/references/other.md"] = "Hidden by override"
	files["/mine/release-notes/references/build.sh"] = "Not a reference"
	local r = t.run({ files = files, roots = ROOTS })
	r:start({})
	local function read(reference)
		return r:tool("skill", { name = "release-notes", reference = reference })
	end
	local text, loaded = read(ref)
	t.contains(text, ref)
	t.equal(loaded, { name = "release-notes", reference = ref, instructions = "# Local format" })
	for _, path in {
		"references/other.md", "references/../SKILL.md", "references//format/README.md",
		"/mine/release-notes/SKILL.md", "SKILL.md", "references/build.sh", "",
	} do
		t.equal(pcall(read, path), false, path)
	end
end)

t.case("examples only copy modules and tests from a listed skill", function()
	local files = table.clone(FILES)
	local root = "/mine/release-notes/examples/notes/"
	local app = {
		["app.luau"] = 'return require("follow-ups")',
		["follow-ups.luau"] = "return {}",
		["tests/notes.luau"] = "return true",
	}
	local agent = {
		["agent.luau"] = 'return require("pr-checks")',
		["programs/pr-checks.luau"] = "return {}",
		["tests/pr-checks.luau"] = "return true",
	}
	files["/shipped/heiko-agents/SKILL.md"] = "---\ndescription: Agent programs\n---\nLoad pr-checks."
	for path, source in app do files[root .. path] = source end
	for path, source in agent do files["/shipped/heiko-agents/examples/pr-checks/" .. path] = source end
	files[root .. "tests/nested/ignored.luau"] = "unused"
	files[root .. "private/ignored.luau"] = "unused"
	files[root .. "heiko.toml"] = "unused"
	local r = t.run({ owner = "milo", files = files, roots = ROOTS })
	t.contains(r:start({}).instructions, "heiko-agents")
	local _, skill = r:tool("skill", { name = "heiko-agents" })
	t.contains(skill.instructions, "pr-checks")
	local function load(name, example)
		return r:tool("skill_example", { name = name, example = example })
	end
	t.equal(load("release-notes", "notes"), { files = app })
	t.equal(load("heiko-agents", "pr-checks"), { files = agent })
	for _, example in { "absent", "../examples/notes", "/tmp", "notes/tests", "not valid" } do
		t.equal(pcall(load, "release-notes", example), false)
	end
	t.equal(pcall(load, "missing", "notes"), false)
end)

t.case("private skills are searched in the current owner only", function()
	local shared = {}
	local function session(owner, word)
		local root = "/home/agent/skills"
		local r = t.run({
			owner = owner, store = shared, app_store = shared,
			roots = { skills = root },
			files = { [root .. "/review/SKILL.md"] = "---\ndescription: Reviews\n---\n" .. word },
		})
		r:start({})
		return r
	end
	local milo = session("milo", "dandelion")
	local peer = session("peer", "orchard")
	t.equal(#milo:tool("search_skills", { query = "dandelion" }).skills, 1)
	t.equal(#peer:tool("search_skills", { query = "dandelion" }).skills, 0)
	t.equal(milo:call(function()
		return #heiko.search.app.query("dandelion")
	end), 0)
end)
