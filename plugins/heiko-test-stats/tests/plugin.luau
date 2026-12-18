local heiko = require("heiko")
local t = heiko.test
local g = t.gen

t.property("nextest summaries preserve passed and total counts across ANSI", function(draw)
	local total = draw(g.integers({ min = 0, max = 5000 }))
	local passed = draw(g.integers({ min = 0, max = total }))
	local text = string.format(
		"Starting 3 tests\n     Summary [   4.200s] %d tests run: %d \27[32mpassed\27[0m, 0 skipped\n",
		total,
		passed
	)
	local run = t.run({})
	run:after_tool_result({ id = "c1", name = "exec_command", args = {}, ok = passed == total, text = text })
	local stat = run:view().calls.c1.stat
	t.equal(stat.name, "tests passed")
	t.equal(stat.state, passed .. " of " .. total)
	t.equal(stat.tone, passed == total and "neutral" or "bad")
end, { cases = 100 })

t.case("parses cargo test, pytest, vitest, jest, and go test summaries", function()
	t.equal(heiko.text.test_summary("test result: ok. 18 passed; 0 failed; 1 ignored"), { passed = 18, total = 18 })
	t.equal(heiko.text.test_summary("test result: FAILED. 15 passed; 3 failed; 0 ignored"), { passed = 15, total = 18 })
	t.equal(heiko.text.test_summary("===== 10 passed, 2 failed in 1.42s ====="), { passed = 10, total = 12 })
	t.equal(heiko.text.test_summary("===== 42 passed in 0.88s ====="), { passed = 42, total = 42 })
	t.equal(heiko.text.test_summary("Tests:       2 failed, 10 passed, 12 total"), { passed = 10, total = 12 })
	t.equal(heiko.text.test_summary(" Tests  1 failed | 9 passed (10)"), { passed = 9, total = 10 })
	t.equal(heiko.text.test_summary(" Tests  24 passed (24)"), { passed = 24, total = 24 })
	t.equal(
		heiko.text.test_summary("=== RUN TestA\n--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.01s)\nFAIL"),
		{ passed = 1, total = 2 }
	)
	t.equal(heiko.text.test_summary("echo hello world"), nil)
end)

t.case("ignores non-exec_command tools and caps retained stats", function()
	local run = t.run({})
	run:after_tool_result({
		id = "r1",
		name = "read",
		args = {},
		ok = true,
		text = "10 tests run: 10 passed",
	})
	t.equal(run:view(), {})

	-- Duplicate call id updates in place without duplicating entries, and
	-- retaining more than 256 calls evicts the oldest entries FIFO.
	for i = 1, 260 do
		run:after_tool_result({
			id = "c" .. i,
			name = "exec_command",
			args = {},
			ok = true,
			text = string.format("Summary [0.1s] %d tests run: %d passed, 0 skipped", i, i),
		})
	end
	run:after_tool_result({
		id = "c260",
		name = "exec_command",
		args = {},
		ok = false,
		text = "Summary [0.1s] 10 tests run: 7 passed, 0 skipped",
	})
	local calls = run:view().calls
	local count = 0
	for _ in pairs(calls) do
		count += 1
	end
	t.equal(count, 256, "caps retained stats at 256")
	t.equal(calls.c1, nil, "oldest entry evicted")
	t.equal(calls.c4, nil, "4th oldest entry evicted")
	t.equal(calls.c5 ~= nil, true, "5th entry retained")
	t.equal(calls.c260.stat.state, "7 of 10", "duplicate call id updated in place")
	t.equal(calls.c260.stat.tone, "bad")
end)
