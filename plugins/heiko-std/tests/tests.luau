-- `heiko.tests`: the counts a test runner's output ends with.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local tests = heiko.tests

t.case("summary reads each runner's summary line", function()
	t.equal(
		tests.summary("     Summary [   4.200s] 12 tests run: 11 passed, 1 skipped"),
		{ passed = 11, total = 12 }
	)
	t.equal(tests.summary("test result: ok. 18 passed; 0 failed; 1 ignored"), { passed = 18, total = 18 })
	t.equal(tests.summary("test result: FAILED. 15 passed; 3 failed; 0 ignored"), { passed = 15, total = 18 })
	t.equal(tests.summary("===== 10 passed, 2 failed in 1.42s ====="), { passed = 10, total = 12 })
	t.equal(tests.summary("===== 42 passed in 0.88s ====="), { passed = 42, total = 42 })
	t.equal(tests.summary("== 3 passed, 1 failed, 2 errors in 0.5s =="), { passed = 3, total = 6 })
	t.equal(tests.summary("Tests:       2 failed, 10 passed, 12 total"), { passed = 10, total = 12 })
	t.equal(tests.summary(" Tests  1 failed | 9 passed (10)"), { passed = 9, total = 10 })
	t.equal(tests.summary(" Tests  24 passed (24)"), { passed = 24, total = 24 })
	t.equal(
		tests.summary("=== RUN TestA\n--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.01s)\nFAIL"),
		{ passed = 1, total = 2 }
	)
end)

t.case("summary is nil for what is no test output, and takes the last summary", function()
	t.equal(tests.summary("echo hello world"), nil)
	t.equal(tests.summary(""), nil)
	t.equal(tests.summary(nil), nil)
	t.equal(tests.summary(42), nil)
	t.equal(
		tests.summary("test result: ok. 1 passed; 0 failed;\nmore\ntest result: FAILED. 2 passed; 3 failed;\n"),
		{ passed = 2, total = 5 }
	)
	-- A summary line wins over `--- PASS:` lines.
	t.equal(tests.summary("--- PASS: TestA (0.00s)\n== 4 passed in 0.1s =="), { passed = 4, total = 4 })
end)

t.property("summary keeps the counts of a summary line, colored or not", function(draw)
	local total = draw(g.integers({ min = 0, max = 5000 }))
	local passed = draw(g.integers({ min = 0, max = total }))
	local plain =
		string.format("Starting\n     Summary [   4.200s] %d tests run: %d passed, 0 skipped\n", total, passed)
	local colored =
		string.format("     Summary [   4.200s] %d tests run: %d \27[32mpassed\27[0m, 0 skipped\n", total, passed)
	t.equal(tests.summary(plain), { passed = passed, total = total })
	t.equal(tests.summary(colored), { passed = passed, total = total })
	local result = string.format("test result: ok. %d passed; %d failed; 0 ignored", passed, total - passed)
	t.equal(tests.summary(result), { passed = passed, total = total })
end)
