local heiko = require("heiko")
local t = heiko.test

t.case("takes the first sentence", function()
	t.equal(t.run({}):title({ task = "fix the login. Then deploy.", model = "m" }), "Fix the login")
end)

t.case("shortens a long one, including multi-byte UTF-8", function()
	local title = t.run({}):title({ task = string.rep("word ", 20), model = "m" })
	t.equal(utf8.len(title) <= 36, true)
	t.starts_with(title, "Word")
	local utf = t.run({}):title({ task = string.rep("語", 40), model = "m" })
	t.equal(utf8.len(utf), 36)
	t.ends_with(utf, "…")
end)

t.case("writes none for an empty task", function()
	t.equal(t.run({}):title({ task = "   ", model = "m" }), nil)
end)

-- For any task: no title, or a short one with no end of a sentence in it.
t.property("a title is short and one sentence", function(draw)
	local task = draw(t.gen.text({ max = 80, codec = "ascii" }))
	local title = t.run({}):title({ task = task, model = "m" })
	if title ~= nil then
		t.equal(#title <= 38, true, title)
		t.equal(string.find(title, "[%.!?\n]") == nil, true, title)
	end
end)
