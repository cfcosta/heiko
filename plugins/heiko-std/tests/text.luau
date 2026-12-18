-- `heiko.text`: white space as Unicode has it, and text cut by its
-- characters, not its bytes.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local text = heiko.text

-- Characters of one to four bytes, and white space of both kinds.
local units = g.sampled_from({ "a", "Z", "é", "語", "🦀", " ", "\t", "\n", "\u{A0}", "\u{2003}", "\u{3000}" })

local function drawn(draw, max)
	return table.concat(draw(g.lists(units, { min = 0, max = max or 40 })))
end

local function space_at(s, byte)
	return text.is_space(utf8.codepoint(s, byte))
end

t.case("white space is Unicode's, and nothing else", function()
	for _, code in ipairs({ 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, 0x85, 0xA0, 0x1680, 0x2000, 0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000 }) do
		t.equal(text.is_space(code), true, string.format("U+%04X", code))
	end
	-- The neighbours, and the zero-width ones, which are not white space.
	for _, code in ipairs({ 0x08, 0x0E, 0x1F, 0x21, 0x84, 0x86, 0x9F, 0xA1, 0x180E, 0x1FFF, 0x200B, 0x200D, 0x2060, 0xFEFF, 0x3001 }) do
		t.equal(text.is_space(code), false, string.format("U+%04X", code))
	end
end)

t.case("trim takes white space off both ends, of any width", function()
	t.equal(text.trim("  a b \n"), "a b")
	t.equal(text.trim("\u{3000}語\u{A0}"), "語")
	t.equal(text.trim(" \t\n"), "")
	t.equal(text.trim(""), "")
	t.equal(text.trim("🦀"), "🦀")
end)

t.property("trimmed text has no white space at its ends, and trims to itself", function(draw)
	local s = drawn(draw)
	local trimmed = text.trim(s)
	t.equal(text.trim(trimmed), trimmed, "once is enough")
	if trimmed ~= "" then
		t.equal(space_at(trimmed, 1), false, "its start")
		t.equal(space_at(trimmed, utf8.offset(trimmed, -1)), false, "its end")
	end
	-- What it took off was white space, and it kept the rest in place.
	local from = string.find(s, trimmed, 1, true)
	t.equal(from ~= nil, true, "a part of the text")
	t.equal(text.trim(string.sub(s, 1, from - 1)), "", "before")
	t.equal(text.trim(string.sub(s, from + #trimmed)), "", "after")
end)

t.case("one line has one space for each run of white space", function()
	t.equal(text.one_line("  a\n\n b\t\u{3000}c  "), "a b c")
	t.equal(text.one_line("\n \t"), "")
	t.equal(text.one_line("語"), "語")
end)

t.property("one line keeps the words, in order, with single spaces", function(draw)
	local s = drawn(draw)
	local line = text.one_line(s)
	t.equal(text.trim(line), line, "no white space at its ends")
	local words = {}
	local at = 1
	for _, code in utf8.codes(line) do
		if text.is_space(code) then
			t.equal(code, 0x20, "only spaces")
			at += 1
		else
			words[at] = (words[at] or "") .. utf8.char(code)
		end
	end
	for n = 1, at do
		t.equal(words[n] ~= nil or line == "", true, "no two spaces together")
	end
	t.equal(text.one_line(line), line, "once is enough")
end)

t.case("a prefix counts characters, and says whether more is left", function()
	t.equal({ text.prefix("héllo", 2) }, { "hé", true })
	t.equal({ text.prefix("héllo", 5) }, { "héllo", false })
	t.equal({ text.prefix("héllo", 9) }, { "héllo", false })
	t.equal({ text.prefix("héllo", 0) }, { "", true })
	t.equal({ text.prefix("", 0) }, { "", false })
end)

t.case("a cut text ends with an ellipsis, in the room it was given", function()
	t.equal(text.cut("retry-after", 20), "retry-after")
	t.equal(text.cut("retry-after", 11), "retry-after")
	t.equal(text.cut("retry-after", 6), "retry…")
	t.equal(text.cut("語語語語", 3), "語語…")
	t.equal(text.cut("ab", 1), "…")
	t.equal(text.cut("ab", 0), "")
end)

t.property("a cut text fits, and is the text's start when it was cut", function(draw)
	local s = drawn(draw)
	local chars = draw(g.integers({ min = 0, max = 50 }))
	local cut = text.cut(s, chars)
	t.equal(utf8.len(cut) <= chars, true, "it fits")
	if utf8.len(s) <= chars then
		t.equal(cut, s, "whole when it fits")
	elseif chars > 0 then
		local kept = string.sub(cut, 1, #cut - #"…")
		t.equal(string.sub(cut, #kept + 1), "…", "an ellipsis last")
		t.equal(string.sub(s, 1, #kept), kept, "the text's start")
		t.equal(utf8.len(cut), chars, "all the room")
	end
	local prefix, more = text.prefix(s, chars)
	t.equal(more, utf8.len(s) > chars, "more is what is past it")
	t.equal(utf8.len(prefix), math.min(chars, utf8.len(s)), "as many as asked, or all")
end)

t.property("the code points of a text make it again", function(draw)
	local s = drawn(draw)
	local codes = text.codes(s)
	t.equal(#codes, utf8.len(s))
	t.equal(utf8.char(table.unpack(codes)), s)
end)

t.property("cut_bytes preserves valid UTF-8 and stays within the byte budget", function(draw)
	local s = drawn(draw)
	local limit = draw(g.integers({ min = 0, max = 60 }))
	local cut, truncated = text.cut_bytes(s, limit)
	t.equal(#cut <= limit, true, "fits in byte budget")
	t.equal(utf8.len(cut) ~= nil, true, "remains valid UTF-8")
	t.equal(string.sub(s, 1, #cut), cut, "is a prefix of original")
	t.equal(truncated, #s > limit, "truncated flag matches")
	if truncated and #cut < #s then
		local next_end = utf8.offset(s, 2, #cut + 1)
		local next_len = next_end and (next_end - (#cut + 1)) or (#s - #cut)
		t.equal(#cut + next_len > limit, true, "maximally packed")
	end
end)

t.case("tail, clip, lines, and escape_rich handle edge cases cleanly", function()
	t.equal(text.tail("héllo", 3), "llo")
	t.equal(text.tail("語語語", 2), "語語")
	t.equal(text.tail("abc", 0), "")
	t.equal(text.clip("abcdefghij", 3, 2), "abc … ij")
	t.equal(text.clip("abcdefghij", 0, 3), "…hij")
	t.equal(text.clip("abcdefghij", 3, 0), "abc…")
	t.equal(text.clip("abc", 3, 3), "abc")
	-- Invalid UTF-8 bytes do not crash tail/clip.
	local bad = "\xff\xfeabc"
	t.equal(text.tail(bad, 2), "bc")
	t.equal(text.clip(bad, 1, 2), "\xff … bc")
	-- Accurate line splitting without double-counting.
	t.equal(text.lines(""), array({}))
	t.equal(text.lines("a"), { "a" })
	t.equal(text.lines("a\nb\n"), { "a", "b" })
	t.equal(text.lines("a\r\nb\r\nc"), { "a", "b", "c" })
	t.equal(text.lines("\n"), { "" })
	t.equal(text.escape_rich("**a_b** `c` [d] ~e~"), "\\*\\*a\\_b\\*\\* \\`c\\` \\[d\\] \\~e\\~")
	-- codes returns an array-marked table even for empty strings.
	t.equal(heiko.values.is_array(text.codes("")), true)
	-- Invalid UTF-8 bytes do not crash trim, one_line, prefix, or cut.
	t.equal(text.trim("  " .. bad .. "\n"), bad)
	t.equal(text.one_line("  " .. bad .. "\t  x "), bad .. " x")
	t.equal({ text.prefix(bad, 2) }, { "\xff\xfe", true })
	t.equal(text.cut(bad, 3), "\xff\xfe…")
end)

t.case("starts_with, ends_with, trim_start, trim_end, blank, first_line, strip_ansi", function()
	t.equal(text.starts_with("heiko-std", "heiko"), true)
	t.equal(text.starts_with("heiko-std", ""), true)
	t.equal(text.starts_with("heiko-std", "std"), false)
	t.equal(text.starts_with(nil, ""), false)
	t.equal(text.ends_with("heiko-std", "std"), true)
	t.equal(text.ends_with("heiko-std", ""), true)
	t.equal(text.ends_with("ab", "abc"), false)
	t.equal(text.ends_with(nil, ""), false)
	t.equal(text.trim_start(" \u{3000}\t語  "), "語  ")
	t.equal(text.trim_start(" \t\n"), "")
	t.equal(text.trim_end("  語\u{A0}\n"), "  語")
	t.equal(text.trim_end(" \t\n"), "")
	t.equal(text.blank(nil), true)
	t.equal(text.blank(json.null), true)
	t.equal(text.blank(" \u{3000}\n"), true)
	t.equal(text.blank(" x "), false)
	t.equal(text.first_line("first\r\nsecond"), "first")
	t.equal(text.first_line("only"), "only")
	t.equal(text.first_line(""), "")
	t.equal(text.first_line(nil), "")
	t.equal(text.strip_ansi("\27[32mPASS\27[0m 10/10"), "PASS 10/10")
	t.equal(text.strip_ansi(nil), "")
end)

t.property("trim_start and trim_end compose to trim, and starts_with/ends_with match slices", function(draw)
	local s = drawn(draw)
	t.equal(text.trim_end(text.trim_start(s)), text.trim(s), "trim_start + trim_end == trim")
	t.equal(text.trim_start(text.trim_end(s)), text.trim(s), "trim_end + trim_start == trim")
	t.equal(text.blank(s), text.trim(s) == "", "blank agrees with trim")
	local prefix = drawn(draw, 8)
	t.equal(text.starts_with(prefix .. s, prefix), true, "starts_with prefix")
	t.equal(text.ends_with(s .. prefix, prefix), true, "ends_with suffix")
end)

t.case("text.list formats 0, 1, 2, and 3+ items in English", function()
	t.equal(text.list(nil), "")
	t.equal(text.list({}), "")
	t.equal(text.list({ "alpha" }), "alpha")
	t.equal(text.list({ "alpha", "beta" }), "alpha and beta")
	t.equal(text.list({ "alpha", "beta", "gamma" }), "alpha, beta and gamma")
	t.equal(text.list({ 1, 2, 3, 4 }), "1, 2, 3 and 4")
end)

t.property("text.list preserves item count and order", function(draw)
	local items = draw(g.lists(g.from_regex("[a-z]{1,6}"), { min = 0, max = 6 }))
	local got = text.list(items)
	if #items == 0 then
		t.equal(got, "")
	elseif #items == 1 then
		t.equal(got, items[1])
	elseif #items == 2 then
		t.equal(got, items[1] .. " and " .. items[2])
	else
		t.ends_with(got, ", " .. items[#items - 1] .. " and " .. items[#items])
		t.starts_with(got, items[1] .. ", ")
	end
end)

t.case("test_summary reads each runner's summary line", function()
	t.equal(
		text.test_summary("     Summary [   4.200s] 12 tests run: 11 passed, 1 skipped"),
		{ passed = 11, total = 12 }
	)
	t.equal(text.test_summary("test result: ok. 18 passed; 0 failed; 1 ignored"), { passed = 18, total = 18 })
	t.equal(text.test_summary("test result: FAILED. 15 passed; 3 failed; 0 ignored"), { passed = 15, total = 18 })
	t.equal(text.test_summary("===== 10 passed, 2 failed in 1.42s ====="), { passed = 10, total = 12 })
	t.equal(text.test_summary("===== 42 passed in 0.88s ====="), { passed = 42, total = 42 })
	t.equal(text.test_summary("== 3 passed, 1 failed, 2 errors in 0.5s =="), { passed = 3, total = 6 })
	t.equal(text.test_summary("Tests:       2 failed, 10 passed, 12 total"), { passed = 10, total = 12 })
	t.equal(text.test_summary(" Tests  1 failed | 9 passed (10)"), { passed = 9, total = 10 })
	t.equal(text.test_summary(" Tests  24 passed (24)"), { passed = 24, total = 24 })
	t.equal(
		text.test_summary("=== RUN TestA\n--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.01s)\nFAIL"),
		{ passed = 1, total = 2 }
	)
end)

t.case("test_summary is nil for what is no test output, and takes the last summary", function()
	t.equal(text.test_summary("echo hello world"), nil)
	t.equal(text.test_summary(""), nil)
	t.equal(text.test_summary(nil), nil)
	t.equal(text.test_summary(42), nil)
	t.equal(
		text.test_summary("test result: ok. 1 passed; 0 failed;\nmore\ntest result: FAILED. 2 passed; 3 failed;\n"),
		{ passed = 2, total = 5 }
	)
	-- A summary line wins over `--- PASS:` lines.
	t.equal(text.test_summary("--- PASS: TestA (0.00s)\n== 4 passed in 0.1s =="), { passed = 4, total = 4 })
end)

t.property("test_summary keeps the counts of a summary line, colored or not", function(draw)
	local total = draw(g.integers({ min = 0, max = 5000 }))
	local passed = draw(g.integers({ min = 0, max = total }))
	local plain =
		string.format("Starting\n     Summary [   4.200s] %d tests run: %d passed, 0 skipped\n", total, passed)
	local colored =
		string.format("     Summary [   4.200s] %d tests run: %d \27[32mpassed\27[0m, 0 skipped\n", total, passed)
	t.equal(text.test_summary(plain), { passed = passed, total = total })
	t.equal(text.test_summary(colored), { passed = passed, total = total })
	local result = string.format("test result: ok. %d passed; %d failed; 0 ignored", passed, total - passed)
	t.equal(text.test_summary(result), { passed = passed, total = total })
end)
