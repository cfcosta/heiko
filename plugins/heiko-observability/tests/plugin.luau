local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local metrics = require("metrics")

t.case("empty run view returns empty table", function()
	local run = t.run({})
	t.equal(run:view(), {})
end)

t.case("aggregates tool latency and errors across multiple calls", function()
	local run = t.run({ now = "2026-01-05T09:00:00Z" })

	-- First `read` call: 2s via before_tool -> after_tool_result clock delta.
	run:before_tool({ id = "c1", name = "read", args = { path = "a.rs" } })
	run:at("2026-01-05T09:00:02Z")
	run:after_tool_result({ id = "c1", name = "read", args = { path = "a.rs" }, ok = true, text = "ok" })

	-- Second `read` call: 5s, fails.
	run:before_tool({ id = "c2", name = "read", args = { path = "missing.rs" } })
	run:at("2026-01-05T09:00:07Z")
	run:after_tool_result({ id = "c2", name = "read", args = { path = "missing.rs" }, ok = false, text = "not found" })

	-- `exec_command` call without prior `before_tool`: uses structured.elapsed_ms.
	run:after_tool_result({
		id = "c3",
		name = "exec_command",
		args = { cmd = "ls" },
		ok = true,
		text = "src\n",
		structured = { elapsed_ms = 350, running = false, exit_code = 0 },
	})

	local view = run:view()
	t.equal(view.inspector ~= nil, true, "inspector view rendered")
	t.equal(t.ui.has_text(view.inspector, "3 calls"), true, "total tool calls")
	t.equal(t.ui.has_text(view.inspector, "1 error"), true, "total tool errors")
	t.equal(t.ui.has_text(view.inspector, "7.4s"), true, "cumulative tool time (7350ms -> 7.4s)")
	t.equal(t.ui.has_text(view.inspector, "5.0s"), true, "max duration for read")
	t.equal(t.ui.has_text(view.inspector, "350ms"), true, "structured elapsed_ms fallback")
	t.equal(t.ui.has_text(view.inspector, "none"), true, "no verification run yet")

	-- Verify table row ordering: `read` (7000ms) appears before `exec_command` (350ms).
	local tables = t.ui.find(view.inspector, "table")
	t.equal(#tables, 1, "one tool breakdown table")
	local rows = tables[1].rows
	t.equal(#rows, 2, "two distinct tools")
	t.equal(rows[1][1].text, "read", "slowest tool first")
	t.equal(rows[1][2].text, "2", "read call count")
	t.equal(rows[1][3].text, "1", "read error count")
	t.equal(rows[1][3].tone, "bad", "non-zero error count toned bad")
	t.equal(rows[2][1].text, "exec_command", "second tool")
	t.equal(rows[2][2].text, "1", "exec_command call count")
	t.equal(rows[2][3].text, "0", "exec_command error count")

	local charts = t.ui.find(view.inspector, "chart")
	t.equal(#charts, 1, "one latency chart")
	t.equal(charts[1].kind, "horizontal_bar")
	t.equal(charts[1].series[1].label, "read")
	t.equal(charts[1].series[1].tone, "bad")
end)

local function metric_by_label(tree, label)
	for _, m in ipairs(t.ui.find(tree, "metric")) do
		if m.label == label then
			return m
		end
	end
	return nil
end

t.case("computes token totals and cache hit ratio including zero-token edge cases", function()
	-- Pure helper edge cases.
	t.equal(metrics.cache_hit_ratio(nil), nil)
	t.equal(metrics.cache_hit_ratio({}), nil)
	t.equal(metrics.cache_hit_ratio({ input = 0, output = 150, cache_read = 0, cache_write = 0 }), nil)
	t.equal(metrics.cache_hit_ratio({ input = 200, cache_read = 800, cache_write = 0 }), 80)
	t.equal(metrics.cache_hit_ratio({ input = 0, cache_read = 1000, cache_write = 0 }), 100)
	t.equal(metrics.cache_hit_ratio({ input = 1000, cache_read = 0, cache_write = 0 }), 0)

	-- Zero-token turn renders em-dash rather than NaN or 0%.
	local zero_run = t.run({})
	zero_run:turn_end({
		turn = 1,
		usage = { input = 0, output = 0, cache_read = 0, cache_write = 0 },
	})
	local zero_view = zero_run:view()
	t.equal(t.ui.has_text(zero_view.inspector, "1 turn"), true)
	t.equal(metric_by_label(zero_view.inspector, "Cache hit").value, "—", "zero prompt tokens shows em-dash")

	-- Multi-turn accumulation across turn_end, and run_end does not double-count.
	local run = t.run({})
	run:turn_end({
		turn = 1,
		usage = { input = 1000, output = 500, cache_read = 3000, cache_write = 1000 },
	})
	run:turn_end({
		turn = 2,
		usage = { input = 500, output = 500, cache_read = 4500, cache_write = 0 },
	})
	run:run_end({
		stop = "EndTurn",
		turns = 2,
		cost = 0.42,
		usage = { input = 1500, output = 1000, cache_read = 7500, cache_write = 1000 },
	})
	local view = run:view()
	-- prompt_in = 1500 + 7500 + 1000 = 10000; cache_read = 7500 -> 75%.
	-- total = 1500 + 1000 + 7500 + 1000 = 11000 -> 11k.
	t.equal(t.ui.has_text(view.inspector, "2 turns"), true)
	local tokens_m = metric_by_label(view.inspector, "Tokens")
	t.equal(tokens_m.value, "11k")
	t.equal(tokens_m.delta, "1k in, 1k out")
	local cache_m = metric_by_label(view.inspector, "Cache hit")
	t.equal(cache_m.value, "75%")
	t.equal(cache_m.delta, "7k read, 1k write")
	local progress = t.ui.find(view.inspector, "progress")
	t.equal(#progress, 1)
	t.equal(progress[1].value, 75)
	-- ADR 0057: never display dollar amounts in the UI.
	t.equal(string.find(json.encode(view.inspector), "$", 1, true), nil, "no dollar amounts in UI")

	-- run_end fallback when no turn_end was seen.
	local end_only = t.run({})
	end_only:run_end({
		stop = "EndTurn",
		turns = 1,
		usage = { input = 200, output = 100, cache_read = 800, cache_write = 0 },
	})
	local end_view = end_only:view()
	t.equal(metric_by_label(end_view.inspector, "Cache hit").value, "80%")
end)

t.property("cache_hit_ratio is nil iff prompt tokens are zero and otherwise in [0, 100]", function(draw)
	local input = draw(g.integers({ min = 0, max = 500000 }))
	local cache_read = draw(g.integers({ min = 0, max = 500000 }))
	local cache_write = draw(g.integers({ min = 0, max = 500000 }))
	local ratio = metrics.cache_hit_ratio({
		input = input,
		cache_read = cache_read,
		cache_write = cache_write,
	})
	if input + cache_read + cache_write == 0 then
		t.equal(ratio, nil)
	else
		t.equal(ratio >= 0 and ratio <= 100, true, "ratio within [0, 100]")
	end
end, { cases = 100 })

t.case("tracks verification status across none, fail, and pass outcomes", function()
	local run = t.run({})

	-- Non-verification command does not set verification status.
	run:after_tool_result({
		id = "c1",
		name = "exec_command",
		args = { cmd = "echo hello" },
		ok = true,
		text = "hello\n",
		structured = { exit_code = 0, running = false, elapsed_ms = 20 },
	})
	local v1 = run:view()
	t.equal(t.ui.has_text(v1.inspector, "none"), true, "verification starts as none")

	-- Still-running background test command is ignored until it exits.
	run:after_tool_result({
		id = "c2",
		name = "exec_command",
		args = { cmd = "cargo nextest run" },
		ok = true,
		text = "Running tests...",
		structured = { running = true, elapsed_ms = 500 },
	})
	t.equal(t.ui.has_text(run:view().inspector, "none"), true, "running command ignored")

	-- Failing test run sets fail status with pass/total counts.
	run:after_tool_result({
		id = "c3",
		name = "exec_command",
		args = { cmd = "cargo nextest run -p heiko-agent" },
		ok = false,
		text = "Summary [ 1.2s] 12 tests run: 10 passed, 2 failed",
		structured = { exit_code = 100, running = false, elapsed_ms = 1200 },
	})
	local v_fail = run:view()
	t.equal(t.ui.has_text(v_fail.inspector, "fail (10/12)"), true, "failing test summary")
	t.equal(t.ui.has_text(v_fail.inspector, "cargo nextest run -p heiko-agent"), true)

	-- Subsequent passing check updates latest status to pass.
	run:after_tool_result({
		id = "c4",
		name = "exec_command",
		args = { cmd = "cargo clippy --workspace --all-targets" },
		ok = true,
		text = "Finished dev profile",
		structured = { exit_code = 0, running = false, elapsed_ms = 3400 },
	})
	local v_pass = run:view()
	t.equal(t.ui.has_text(v_pass.inspector, "pass"), true, "passing clippy check")
	t.equal(t.ui.has_text(v_pass.inspector, "fail"), false, "latest status replaces fail")

	-- Failing lint check without test summary includes exit code.
	run:after_tool_result({
		id = "c5",
		name = "exec_command",
		args = { cmd = "ruff check ." },
		ok = false,
		text = "F401 unused import",
		structured = { exit_code = 1, running = false, elapsed_ms = 110 },
	})
	local v_lint_fail = run:view()
	t.equal(t.ui.has_text(v_lint_fail.inspector, "fail (exit 1)"), true, "exit code shown on check fail")
end)

t.case("tracks context compactions from rewritten hook", function()
	local run = t.run({})
	run:rewritten({ plugin = "heiko-compaction", before = 24, after = 10, drops_conversation = false })
	run:rewritten({ plugin = "heiko-compaction", before = 18, after = 12, drops_conversation = true })
	local view = run:view()
	t.equal(view.inspector ~= nil, true)
	local comp_m = metric_by_label(view.inspector, "Compactions")
	t.equal(comp_m ~= nil, true)
	t.equal(comp_m.value, "2")
	t.equal(comp_m.delta, "-20 msgs")
end)

t.case("formats durations across ms, seconds, and minutes", function()
	t.equal(metrics.format_ms(nil), "—")
	t.equal(metrics.format_ms(-5), "—")
	t.equal(metrics.format_ms(0), "0ms")
	t.equal(metrics.format_ms(450), "450ms")
	t.equal(metrics.format_ms(1250), "1.3s")
	t.equal(metrics.format_ms(65000), "1m 05s")
end)
