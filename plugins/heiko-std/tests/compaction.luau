local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local c = heiko.compaction

t.case("window_of, overfull, backoff_turn, and cut_tail follow compaction rules", function()
	t.equal(c.window_of({ window = 128000 }, { window = 0 }), 128000)
	t.equal(c.window_of({ window = 128000 }, { window = 64000 }), 64000)
	t.equal(c.window_of({ window = nil }, { window = 0 }), nil)
	t.equal(c.overfull(901, 1000, 100), true)
	t.equal(c.overfull(900, 1000, 100), false)
	t.equal(c.overfull(900, nil, 100), false)
	t.equal(c.backoff_turn(10, 1), 12)
	t.equal(c.backoff_turn(10, 10), 42)
	t.equal(c.backoff_turn(10, 10, 16), 26)

	local messages = {
		{ role = "user", text = "u1", tokens = 20 },
		{ role = "assistant", text = "", tokens = 10, calls = { { id = "c1", name = "read" } } },
		{ role = "toolResult", text = "r1", tokens = 50 },
		{ role = "assistant", text = "done", tokens = 10 },
	}
	-- Budget 55 lands inside toolResult (#3), snapping forward to #4 inside user turn #1.
	t.equal(c.cut_tail(messages, 55), { first_kept = 4, split = true, turn_start = 1 })
end)

t.case("format_call_args, format_call_json, and transcript preserve call order and custom labels", function()
	local call = {
		name = "exec_command",
		args = { z = 1, a = "hi" },
		order = { "z", "a" },
	}
	t.equal(c.format_call_args(call), 'z=1, a="hi"')
	t.equal(c.format_call_json(call), '{"z":1,"a":"hi"}')

	local msgs = {
		{ role = "user", text = "check it" },
		{
			role = "assistant",
			thinking = "hmm",
			text = "running",
			calls = {
				{ name = "read", args = { path = "a.rs" }, order = { "path" } },
				{ name = "read", args = { path = "b.rs" }, order = { "path" } },
			},
		},
		{ role = "toolResult", text = "abcdef" },
	}
	t.equal(
		c.transcript(msgs, { result_chars = 3 }),
		'[User]: check it\n\n[Assistant thinking]: hmm\n\n[Assistant]: running\n\n[Assistant tool calls]: read(path="a.rs"); read(path="b.rs")\n\n[Tool result]: abc\n\n[... 3 more characters truncated]'
	)
	t.equal(
		c.transcript(msgs, {
			user_label = "[Person]: ",
			assistant_label = "[Agent]: ",
			thinking = false,
			per_call_label = "[Agent ran]: ",
			result_label = "[Result]: ",
			result_chars = 4,
			truncated = function(more)
				return "\n[... " .. more .. " more characters]"
			end,
		}),
		'[Person]: check it\n\n[Agent]: running\n\n[Agent ran]: read(path="a.rs")\n\n[Agent ran]: read(path="b.rs")\n\n[Result]: abcd\n[... 2 more characters]'
	)
end)

t.property("cut_tail never lands on a toolResult when any non-toolResult exists", function(draw)
	local count = draw(g.integers({ min = 1, max = 10 }))
	local msgs = {}
	local has_non_result = false
	for _ = 1, count do
		local role = draw(g.sampled_from({ "user", "assistant", "toolResult" }))
		if role ~= "toolResult" then
			has_non_result = true
		end
		table.insert(msgs, { role = role, text = "x", tokens = draw(g.integers({ min = 0, max = 30 })) })
	end
	local keep = draw(g.integers({ min = 0, max = 200 }))
	local cut = c.cut_tail(msgs, keep)
	if has_non_result then
		t.equal(msgs[cut.first_kept].role ~= "toolResult", true)
	else
		t.equal(cut.first_kept, 1)
	end
end, { cases = 80 })
