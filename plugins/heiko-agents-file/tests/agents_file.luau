-- heiko-agents-file tests (ADR 0070): deterministic pins and a Hegel property
-- test for UTF-8 boundary truncation at the 32 KiB limit.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local format = require("format")

t.case("a section names AGENTS.md and trims trailing whitespace", function()
	local section = format.section("Run `cargo test`.\n")
	t.equal(
		section,
		"# The repository's instructions\n\nThese are the instructions of the repository you work in, from AGENTS.md at its root. Follow them.\n\nRun `cargo test`."
	)
end)

t.case("start loads AGENTS.md from workspace and skips when missing", function()
	local present = t.run({
		files = {
			["AGENTS.md"] = "Use tabs.\n",
			["test/AGENTS.md"] = "Nested rules apply only in that subdirectory.\n",
		},
	})
	local plan = present:start({})
	t.equal(
		plan.instructions,
		"# The repository's instructions\n\nThese are the instructions of the repository you work in, from AGENTS.md at its root. Follow them.\n\nUse tabs."
	)

	local absent = t.run({ files = {} })
	local empty_plan = absent:start({})
	t.equal(empty_plan, nil)

	local blank = t.run({ files = { ["AGENTS.md"] = "   \n\t \n" } })
	t.equal(blank:start({}), nil)
	t.equal(format.section("  \n"), nil)
end)

local HEAD = format.HEADING
	.. "\n\nThese are the instructions of the repository you work in, from "
	.. format.FILE
	.. " at its root. Follow them.\n\n"

t.case("start truncates an oversized AGENTS.md cleanly on a UTF-8 boundary", function()
	-- 32766 'a' bytes + 4-byte crab emoji = 32770 bytes (> 32768)
	local oversized = string.rep("a", format.LIMIT - 2) .. "🦀tail"
	local r = t.run({ files = { ["AGENTS.md"] = oversized } })
	local plan = r:start({})
	local expected_prefix = HEAD .. string.rep("a", format.LIMIT - 2)
	t.equal(string.sub(plan.instructions, 1, #expected_prefix), expected_prefix)
	t.equal(
		string.find(plan.instructions, "\n\n%[AGENTS%.md was cut here: it is longer than 32 KiB%.", 1) ~= nil,
		true
	)
	t.equal(string.find(plan.instructions, "🦀", 1, true), nil)
end)

t.property("the section keeps the longest UTF-8 prefix within the byte limit", function(draw)
	local chars = { "a", "é", "語", "🦀" }
	local pat_len = draw(g.integers({ min = 1, max = 6 }))
	local pattern = {}
	for i = 1, pat_len do
		pattern[i] = chars[draw(g.integers({ min = 1, max = 4 }))]
	end
	local near_limit = draw(g.booleans())
	local target
	if near_limit then
		target = draw(g.integers({ min = format.LIMIT - 4, max = format.LIMIT + 4 }))
	else
		target = draw(g.integers({ min = 0, max = format.LIMIT + 64 }))
	end

	local parts = {}
	local total = 0
	local idx = 1
	while total < target do
		local ch = pattern[idx]
		table.insert(parts, ch)
		total += #ch
		idx = (idx % pat_len) + 1
	end
	local text = table.concat(parts)
	if target == format.LIMIT and #text > format.LIMIT then
		while #text > format.LIMIT - 4 do
			local last = utf8.offset(text, -1)
			text = string.sub(text, 1, last - 1)
		end
		text ..= string.rep("a", format.LIMIT - #text)
	end

	local section = format.section(text)
	if text == "" then
		t.equal(section, nil)
		return
	end
	t.equal(string.sub(HEAD, 1, #format.HEADING), format.HEADING)

	if #text > format.LIMIT then
		-- Compute exact expected longest valid UTF-8 prefix <= LIMIT.
		local kept_len = 0
		local pos = 1
		while pos <= #text do
			local next_pos = utf8.offset(text, 2, pos)
			local char_end = (next_pos and (next_pos - 1)) or #text
			if char_end > format.LIMIT then
				break
			end
			kept_len = char_end
			pos = char_end + 1
		end
		local expected = HEAD .. string.sub(text, 1, kept_len)
		t.equal(string.sub(section, 1, #expected), expected)
		local note = string.sub(section, #expected + 1)
		t.equal(string.sub(note, 1, 24), "\n\n[AGENTS.md was cut her")
	else
		t.equal(section, HEAD .. text)
	end
end, { cases = 60 })
