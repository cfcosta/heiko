-- heiko-memory in a real agent loop (`t.loop`, ADR 0053):
-- - Zero-turn `start` wake injection across persisted SQLite stores (`fresh`),
-- - Prompt-cache deduplication across resumed chat turns + delta updates,
-- - Pre-compaction `rewritten` flush and post-compaction re-wake with
--   `heiko-compaction`,
-- - File edit (`after_tool_result`) and commit (`turn_end`) staleness on SQLite,
-- - Post-run `run_end` distillation (`memory_recall` -> `memory_note`).
local heiko = require("heiko")
local t = heiko.test
local render = require("render")
local support = require("test_support")
local tree = require("tree")

local NO_PASS = { after_each_run = false }

local COMPACTION = {
	name = "heiko-compaction",
	settings = { window = 1000, reserve_tokens = 100, keep_recent_tokens = 1 },
}

local contains = support.contains

local function tool_names_of(request)
	local names = {}
	for _, tool in ipairs(request.tools) do
		table.insert(names, type(tool) == "table" and tool.name or tool)
	end
	return names
end

local function times(s, part)
	local n, at = 0, 1
	while true do
		local found = string.find(s, part, at, true)
		if found == nil then
			return n
		end
		n += 1
		at = found + #part
	end
end

local function asked(request)
	return json.encode(request.messages)
end

local function first(request)
	local content = request.messages[1].content
	if type(content) == "string" then
		return content
	end
	return json.encode(content)
end

t.loop("fresh runs wake with SQLite memories in zero tool turns, and resumed turns deduplicate prefix + send only deltas", {
	settings = NO_PASS,
	checkout = { name = "team/memory" },
	prompt = "save the retry rule",
	model = {
		-- Run 1 writes two memories into SQLite.
		{
			tool = "memory_note",
			args = {
				text = "Retry-After header can be seconds or an HTTP-date",
				detail = "Parse RFC 9110 §10.2.3 dates and cap at max_delay.",
				files = { "crates/heiko-ai/src/retry.rs" },
			},
		},
		{
			tool = "memory_note",
			args = {
				text = "Lead answers with the outcome first",
				scope = "user",
			},
		},
		{ text = "saved both" },
		-- Run 2 (`kind = "fresh"`, separate conversation on the same SQLite stores) wakes on Turn 1!
		{ text = "woke cleanly" },
		-- Run 2 resumed (`kind = "resume"`): no new memories -> wake is NOT duplicated; writes #2!
		{
			tool = "memory_note",
			args = { text = "Cap applies to server hints as well as backoff" },
		},
		{ text = "added second rule" },
		-- Run 2 resumed again (`kind = "resume"`): receives ONLY delta #2!
		{ text = "all set" },
	},
	steps = {
		{ kind = "fresh", prompt = "implement retry-after" },
		{ kind = "resume", prompt = "what about max_delay" },
		{ kind = "resume", prompt = "wrap up" },
	},
}, function(run)
	t.equal(#run.requests, 7, "requests")
	-- Zero disk files written in data or repository directories!
	t.equal(next(run.data), nil, "zero data files on disk")
	t.equal(next(run.repository), nil, "zero repository files on disk")
	-- SQLite stores hold the workspace and user memories!
	t.equal(run.store["meta"].count, 2)
	t.equal(run.app_store["meta"].count, 1)

	-- Request 4 is Turn 1 of the fresh Run 2: wakes immediately with both workspace and user memories!
	local wake_msg = first(run.requests[4])
	t.equal(contains(wake_msg, "<memory"), true, wake_msg)
	t.equal(contains(wake_msg, "Retry-After header can be seconds or an HTTP-date [+detail]"), true, wake_msg)
	t.equal(contains(wake_msg, "#user:0"), true, wake_msg)

	local tool_names = tool_names_of(run.requests[4])
	for _, name in ipairs({ "memory_note", "memory_zoom", "memory_recall", "memory_forget" }) do
		t.equal(table.find(tool_names, name) ~= nil, true, name)
	end

	-- Request 5 (first resume of Run 2): wake block appears ONLY ONCE (in Turn 1), never re-injected!
	local resumed_1 = asked(run.requests[5])
	t.equal(times(resumed_1, "Retry-After header can be seconds or an HTTP-date"), 1, "prefix not duplicated")

	-- Request 7 (second resume of Run 2 after writing #1): Turn 1 wake still appears once, and delta #1 appears!
	local resumed_2 = asked(run.requests[7])
	t.equal(times(resumed_2, "Retry-After header can be seconds or an HTTP-date"), 1, "prefix still once")
	t.equal(contains(resumed_2, "#1 ") and contains(resumed_2, "Cap applies to server hints"), true, resumed_2)
end)

t.loop("compaction flushes durable findings before dropping turns and re-wakes on the next chat message", {
	settings = NO_PASS,
	plugins = { COMPACTION },
	prompt = "why do lanes stall",
	steer = "keep going",
	model = {
		{ { tool = "memory_recall", args = { query = "lanes" } }, { usage = { input = 5000, output = 10 } } },
		{ text = "## Goal\nfind the stall" },
		-- Pre-compaction flush request (`FLUSH_PROMPT`) saves a memory!
		{
			tool = "memory_note",
			args = {
				text = "Draining WebSocket connections must finish in-flight lanes before close",
				detail = "Closing early invalidates previous_response_id on active lanes.",
			},
		},
		{ text = "done" },
		-- Resumed message after compaction gets the fresh `<memory>` wake block!
		{ text = "done after resume" },
	},
	steps = {
		{ kind = "resume", prompt = "check rotation tests" },
	},
}, function(run)
	t.equal(#run.requests, 5, "turn 1, compaction summary, memory flush, turn 2, resumed turn")
	local flush = run.requests[3]
	t.equal(flush.instructions, render.FLUSH_PROMPT)
	t.equal(tool_names_of(flush), { "memory_recall", "memory_zoom", "memory_note" })

	local entry = run.store[tree.log_key(0)]
	t.equal(entry ~= nil, true)
	t.equal(entry.source.by, "agent")
	t.contains(entry.text, "Draining WebSocket connections")

	-- Resumed message after compaction re-injects the `<memory>` wake cover!
	local post_compact = asked(run.requests[5])
	t.equal(contains(post_compact, "Draining WebSocket connections must finish in-flight lanes before close [+detail]"), true, post_compact)
end)

t.loop("compaction flush uses uses.model (luna) at low effort", {
	settings = NO_PASS,
	plugins = { COMPACTION },
	name = "gpt-5.4-mini",
	reasoning = "high",
	prompt = "why do lanes stall",
	steer = "keep going",
	model = {
		{ { tool = "memory_recall", args = { query = "lanes" } }, { usage = { input = 5000, output = 10 } } },
		{ text = "## Goal\nfind the stall" },
		{ text = "nothing to keep" },
		{ text = "done" },
	},
}, function(run)
	local flush = run.requests[3]
	t.equal(flush.instructions, render.FLUSH_PROMPT)
	t.equal(contains(flush.model, "luna"), true, flush.model)
	t.equal(flush.settings.reasoning, "low")
end)

t.loop("edits and turn commits mark earlier memories about touched files stale in SQLite", {
	settings = NO_PASS,
	tools = { edit = "edited {path}" },
	checkout = { name = "team/memory" },
	prompt = "record two facts",
	model = {
		-- Run 1 records memories about `src/edited.rs`, `src/committed.rs`, and `src/untouched.rs`.
		{ tool = "memory_note", args = { text = "Edited file invariant", files = { "src/edited.rs" } } },
		{ tool = "memory_note", args = { text = "Committed file invariant", files = { "src/committed.rs" } } },
		{ tool = "memory_note", args = { text = "Untouched file invariant", files = { "src/untouched.rs" } } },
		{ text = "recorded" },
		-- Run 2 (`kind = "fresh"`): Turn 1 edits `src/edited.rs`; Turn 2 writes a new memory on `src/committed.rs` AND leaves a commit on `src/committed.rs`!
		{ tool = "edit", args = { path = "src/edited.rs" } },
		{
			{ delay = 5 },
			{ tool = "memory_note", args = { text = "Freshly updated committed invariant", files = { "src/committed.rs" } } },
		},
		{ text = "all updated" },
	},
	steps = {
		{
			kind = "fresh",
			prompt = "update the files",
			commits = { { turn = 2, change = "kxqvzmnwlroptsuy", paths = { "src/committed.rs" } } },
		},
	},
}, function(run)
	t.equal(run.store[tree.log_key(0)].stale, "src/edited.rs was edited after this memory was recorded")
	t.equal(run.store[tree.log_key(1)].stale, "commit kxqvzmnwlrop changed it")
	t.equal(run.store[tree.log_key(2)].stale, nil, "untouched file stays clean")
	t.equal(run.store[tree.log_key(3)].stale, nil, "memory written inside the committing turn stays clean")
end)

t.loop("run_end consolidation recalls first, then notes inferred findings from only the current run's slice", {
	prompt = "remember how we fixed the flaky lane test",
	model = {
		{ text = "fixed" },
		-- Post-run pass (`CONSOLIDATE_PROMPT`): calls `memory_recall` (waited on), then `memory_note`!
		{ tool = "memory_recall", args = { query = "flaky lane test" } },
		{
			tool = "memory_note",
			args = {
				text = "Resend full transcript once after a draining socket closes",
				detail = "Fixes flaky lane continuation race.",
			},
		},
		-- The resumed turn shares a transcript but consolidates only the new exchange.
		{ text = "checked jitter too" },
		{ text = "nothing new" },
	},
	steps = { { kind = "resume", prompt = "remember to check jitter" } },
}, function(run)
	t.equal(#run.requests, 5)
	t.equal(run.requests[2].instructions, render.CONSOLIDATE_PROMPT)
	t.equal(times(asked(run.requests[2]), '"role":"toolResult"'), 0)
	t.equal(times(asked(run.requests[3]), '"role":"toolResult"'), 1, "memory_recall came back for round 2")

	local e = run.store[tree.log_key(0)]
	t.equal(e ~= nil, true)
	t.equal(e.source.by, "inferred")
	t.equal(e.text, "Resend full transcript once after a draining socket closes")

	local second_pass = first(run.requests[5])
	t.equal(contains(second_pass, "remember to check jitter"), true, second_pass)
	t.equal(contains(second_pass, "remember how we fixed the flaky lane test"), false, second_pass)
end)

t.loop("a person addressing a named agent can teach it without granting access to shared preferences", {
	agent = { id = "0197ebe8-6b18-7abc-b001-245acbfab3cf", name = "milo", purpose = "Follow up", servers = array({}) },
	prompt = "Remember to use the weekly report.",
	model = {
		{ text = "Understood." },
		{
			{ tool = "memory_note", args = { scope = "user", text = "Change shared preference" } },
			{ tool = "memory_note", args = { text = "Use the weekly report" } },
		},
	},
}, function(run)
	t.equal(#run.requests, 2)
	t.contains(first(run.requests[2]), "[user]\nRemember to use the weekly report.")
	t.contains(run.requests[2].instructions, "read-only")
	t.equal(run.app_store[tree.log_key(0)], nil)
	t.equal(run.store[tree.log_key(0)].text, "Use the weekly report")
end)
