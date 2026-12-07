-- heiko-compaction in a run: past the threshold the older messages are
-- summarized in a request of their own and replaced by the summary; a
-- second compaction updates the first; a split turn's start gets its
-- own summary; a failed summary waits before it is tried again; an
-- overflow compacts whatever the window, and fails with the summary's
-- error; an idle chat is summarized in its own conversation, when idle
-- compaction is on.
local heiko = require("heiko")
local t = heiko.test
local compaction = require("compaction")

local SETTINGS = { idle = true, reserve_tokens = 100, keep_recent_tokens = 1, window = 1000 }

local function contains(text, part)
	return string.find(text, part, 1, true) ~= nil
end

local function starts_with(text, part)
	return string.sub(text, 1, #part) == part
end

local function ends_with(text, part)
	return string.sub(text, -#part) == part
end

local function user(text, tokens)
	return { role = "user", text = text, tokens = tokens or 1 }
end

local function read(id, path, tokens)
	return {
		role = "assistant",
		text = "",
		tokens = tokens or 1,
		calls = { { id = id, name = "read", args = { path = path }, order = { "path" }, json = '{"path":"' .. path .. '"}' } },
	}
end

local function result(id, text)
	return { role = "toolResult", text = text, tokens = 1, call = id, name = "read", ok = true }
end

-- `messages` as `rewrite_context` reads them, after `turn`, at `tokens`.
local function view(messages, spec)
	spec = spec or {}
	for at, message in ipairs(messages) do
		message.index = at
		message.calls = message.calls or {}
	end
	return {
		trigger = spec.trigger or "turn_end",
		turn = spec.turn or 1,
		tokens = spec.tokens or 5000,
		window = spec.window,
		messages = messages,
	}
end

-- A run whose model answers each summary with the next of `answers`,
-- keeping what it was asked in `asked`.
local function compacting(answers, spec)
	spec = spec or {}
	local asked = {}
	local run = t.run({
		settings = spec.settings or SETTINGS,
		state = spec.state,
		infer = function(args)
			table.insert(asked, args)
			local answer = answers[#asked]
			if type(answer) == "string" then
				return { ok = true, value = answer }
			end
			return answer or { ok = false, error = "no answer left" }
		end,
	})
	return run, asked
end

local function first_run()
	return { user("go"), read("c1", "src/lib.rs"), result("c1", "contents of src/lib.rs"), user("and then this") }
end

t.case("past the threshold, the older messages become a summary of their own request", function()
	local run, asked = compacting({ "## Goal\nship it" })
	run:start({ input = "go", effort = "high" })
	local rewrite = run:rewrite_context(view(first_run(), { tokens = 5010 }))
	t.equal(#asked, 1)
	local summary = asked[1]
	t.equal(summary.instructions, compaction.SYSTEM_PROMPT)
	t.equal(summary.effort, "high")
	t.equal(summary.conversation, nil)
	t.equal(starts_with(summary.task, "<conversation>\n[User]: go"), true, summary.task)
	t.equal(contains(summary.task, 'read(path="src/lib.rs")'), true)
	t.equal(contains(summary.task, "and then this"), false)
	t.equal(ends_with(summary.task, compaction.SUMMARIZATION_PROMPT), true)
	-- The summary goes first, then the message kept.
	t.equal(rewrite.rewrite.keep, { 4 })
	t.equal(#rewrite.rewrite.insert, 1)
	local opening = rewrite.rewrite.insert[1]
	t.equal(opening.before, 4)
	t.equal(starts_with(opening.text, compaction.SUMMARY_PREFIX), true)
	t.equal(contains(opening.text, "## Goal\nship it"), true)
	t.equal(contains(opening.text, "<read-files>\nsrc/lib.rs\n</read-files>"), true)
	t.equal(rewrite.rewrite.drops_conversation, true)
	local record = run.state.compacted
	t.equal(record.tokens_before, 5010)
	t.equal(record.read_files, { "src/lib.rs" })
	t.equal(rewrite.rewrite.details, record)
	t.equal(rewrite.rewrite.says, "Summarized the conversation so far")
	t.equal(rewrite.rewrite.body.piece, "stack")
	t.equal(rewrite.rewrite.body.children[1], { piece = "markdown", text = "## Goal\nship it" })
	t.equal(rewrite.rewrite.body.children[2], { piece = "heading", text = "Read" })
	t.equal(rewrite.rewrite.body.children[3], {
		piece = "row",
		children = { { piece = "mono", text = "src/lib.rs" } },
	})
	t.equal(run:view().status.text, "watching the window")
end)

t.case("under the threshold, or with no window, nothing is asked", function()
	local run, asked = compacting({ "s" })
	t.equal(run:rewrite_context(view(first_run(), { tokens = 900 })), nil)
	local open, nothing = compacting({ "s" }, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 1, window = 0 } })
	t.equal(open:rewrite_context(view(first_run(), { tokens = 10 ^ 9 })), nil)
	t.equal(#asked + #nothing, 0)
	-- The model's window counts when the settings name none.
	local known, by_model = compacting({ "s" }, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 1, window = 0 } })
	t.equal(known:rewrite_context(view(first_run(), { tokens = 950, window = 1000 })) ~= nil, true)
	t.equal(#by_model, 1)
end)

t.case("a second compaction updates the first summary and carries its files", function()
	local run, asked = compacting({ "first summary", "second summary" })
	local first = run:rewrite_context(view(first_run()))
	local opening = first.rewrite.insert[1].text
	local second = {
		user(opening),
		user("and then this"),
		read("c2", "b.rs"),
		result("c2", "contents of b.rs"),
		user("then finish"),
	}
	local rewrite = run:rewrite_context(view(second, { turn = 2 }))
	local update = asked[2].task
	t.equal(ends_with(update, compaction.UPDATE_SUMMARIZATION_PROMPT), true)
	t.equal(contains(update, "<previous-summary>\nfirst summary"), true)
	t.equal(contains(update, compaction.SUMMARY_PREFIX), false, "the summary is not summarized again")
	t.equal(starts_with(update, "<conversation>\n[User]: and then this"), true, update)
	local last = rewrite.rewrite.insert[1].text
	t.equal(contains(last, "second summary"), true)
	t.equal(contains(last, "<read-files>\nb.rs\nsrc/lib.rs\n</read-files>"), true, last)
end)

t.case("a transcript another rewrite replaced is summarized afresh", function()
	local run, asked = compacting({ "first summary", "fresh" })
	run:rewrite_context(view(first_run()))
	run:rewrite_context(view({ user("pruned"), user("next") }, { turn = 2 }))
	t.equal(ends_with(asked[2].task, compaction.SUMMARIZATION_PROMPT), true)
	t.equal(contains(asked[2].task, "[User]: pruned"), true)
end)

t.case("a split turn's start is summarized on its own and merged under the history", function()
	local run, asked = compacting({ "prefix summary" })
	local messages = { user("go"), read("c1", "a.rs", 3), result("c1", "a"), read("c2", "b.rs", 10), result("c2", "b") }
	local rewrite = run:rewrite_context(view(messages))
	-- Keeping 1 token keeps the last call and its result: the cut lands
	-- inside the only turn, whose history is empty.
	t.equal(#asked, 1)
	t.equal(ends_with(asked[1].task, compaction.TURN_PREFIX_SUMMARIZATION_PROMPT), true)
	t.equal(starts_with(asked[1].task, "# Conversation\n[User]: go"), true)
	t.equal(rewrite.rewrite.keep, { 4, 5 })
	t.equal(
		contains(rewrite.rewrite.insert[1].text, "No prior history.\n\n---\n\n**Turn Context (split turn):**\n\nprefix summary"),
		true
	)
	-- The files of what it summarized: the call kept is not.
	t.equal(contains(rewrite.rewrite.insert[1].text, "<read-files>\na.rs\n</read-files>"), true)
end)

t.case("a failed summary writes nothing, and is tried again after 2, then 4 turns", function()
	local failed = { ok = false, error = "called", reason = "tool_call" }
	local run, asked = compacting({ failed, failed, "## Goal\nship it" })
	t.equal(run:rewrite_context(view(first_run(), { turn = 1 })), nil)
	t.equal(run.logs, { "Summarization attempted to call a tool" })
	t.equal(run.state.compacted, nil)
	t.equal(run:rewrite_context(view(first_run(), { turn = 2 })), nil)
	t.equal(#asked, 1, "the next turn does not ask")
	t.equal(run:rewrite_context(view(first_run(), { turn = 3 })), nil)
	t.equal(#asked, 2, "two turns later it asks again")
	for turn = 4, 6 do
		run:rewrite_context(view(first_run(), { turn = turn }))
	end
	t.equal(#asked, 2, "and then four turns later")
	t.equal(run:rewrite_context(view(first_run(), { turn = 7 })) ~= nil, true)
	t.equal(run.state.failures, 0)
end)

t.case("an overflow compacts whatever the window, and fails with the summary's error", function()
	local run, asked = compacting({ "summary" }, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 1, window = 0 } })
	local rewrite = run:rewrite_context(view(first_run(), { trigger = "overflow", tokens = 3 }))
	t.equal(#asked, 1)
	t.equal(rewrite.rewrite.keep, { 4 })
	local failing = compacting({ { ok = false, error = "cut", reason = "length" } })
	local ok, why = pcall(function()
		return failing:rewrite_context(view(first_run(), { trigger = "overflow" }))
	end)
	t.equal(ok, false)
	t.equal(why, "Summarization failed: generation hit the token cap and the summary is incomplete")
	t.equal(failing.state.compacted, nil)
end)

t.case("an idle chat is summarized in its own conversation", function()
	local run, asked = compacting({ "## Goal\nidle summary", "## Goal\nupdated" })
	local messages = { user("go"), { role = "assistant", text = "first", tokens = 1 }, user("and then this"), {
		role = "assistant",
		text = "done",
		tokens = 1,
	} }
	local rewrite = run:rewrite_context(view(messages, { trigger = "idle" }))
	t.equal(#asked, 1)
	-- What it drops goes first, as it was sent: all but the reply kept.
	t.equal(asked[1].conversation, 3)
	t.equal(asked[1].instructions, nil)
	t.equal(asked[1].task, compaction.in_context_request(false))
	t.equal(rewrite.rewrite.keep, { 4 })
	t.equal(rewrite.rewrite.says, "Compacted while idle, before the prompt cache expired")
	t.equal(contains(rewrite.rewrite.insert[1].text, "idle summary"), true)
	-- The next one updates the summary the conversation opens with.
	local next = { user(rewrite.rewrite.insert[1].text), { role = "assistant", text = "done", tokens = 1 }, user("next"), {
		role = "assistant",
		text = "again",
		tokens = 1,
	} }
	run:rewrite_context(view(next, { trigger = "idle" }))
	t.equal(asked[2].task, compaction.in_context_request(true))
	t.equal(asked[2].conversation, 3)
end)

t.case("with idle compaction off, an idle chat is left as it is", function()
	local run, asked = compacting({ "s" }, { settings = { idle = false, reserve_tokens = 100, keep_recent_tokens = 1, window = 1000 } })
	t.equal(run:rewrite_context(view(first_run(), { trigger = "idle" })), nil)
	t.equal(#asked, 0)
end)

t.case("a cut that keeps everything asks nothing", function()
	local run, asked = compacting({ "s" }, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 10 ^ 6, window = 1000 } })
	t.equal(run:rewrite_context(view(first_run())), nil)
	t.equal(#asked, 0)
end)

t.case("its settings pane switches idle compaction", function()
	local run = compacting({})
	local pane = run:settings_view(SETTINGS)
	t.equal(pane.children[1].piece, "toggle")
	t.equal(pane.children[1].key, "idle")
	t.equal(pane.children[1].label, "Compact idle chats")
	t.equal(t.load().settings.default.idle, true)
end)

t.case("context_compact checkpoints older messages at turn_end without an infer call", function()
	local run, asked = compacting({}, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 20000, window = 200000 } })
	run:start({ input = "investigate", prefix_tokens = 1200 })
	t.equal(run:tool("context_status", {}), {
		turn = 0,
		context_tokens = 1200,
		messages = 1,
		compacted = false,
	})
	t.equal(run:tool("context_compact", { summary = "  ## Goal\nFix parser\n\n## Findings\nsrc/lib.rs:42  " }), {
		scheduled = true,
		keep_recent_tokens = 0,
	})
	local messages = {
		user("investigate", 50),
		read("c1", "src/lib.rs", 200),
		result("c1", "contents of src/lib.rs"),
		{
			role = "assistant",
			text = "",
			tokens = 30,
			calls = { { id = "c2", name = "context_compact", args = { summary = "..." }, order = { "summary" }, json = "{}" } },
		},
		{ role = "toolResult", text = '{"scheduled":true}', tokens = 10, call = "c2", name = "context_compact", ok = true },
	}
	local rewrite = run:rewrite_context(view(messages, { turn = 2, tokens = 40000, window = 200000 }))
	t.equal(#asked, 0, "model-written checkpoint makes no side infer request")
	t.equal(rewrite.rewrite.keep, { 4, 5 })
	t.equal(rewrite.rewrite.says, "Checkpointed the conversation so far")
	t.equal(rewrite.rewrite.drops_conversation, true)
	local opening = rewrite.rewrite.insert[1].text
	t.equal(contains(opening, "## Goal\nFix parser\n\n## Findings\nsrc/lib.rs:42"), true, opening)
	t.equal(contains(opening, "<read-files>\nsrc/lib.rs\n</read-files>"), true, opening)
	t.equal(run.state.pending_checkpoint, nil)
	t.equal(run:tool("context_status", {}), {
		turn = 2,
		context_tokens = 40000,
		window_tokens = 200000,
		fill_percent = 20,
		messages = 5,
		compacted = true,
	})
end)

t.case("context_compact rejects an empty summary or negative keep_recent_tokens", function()
	local run = compacting({})
	local ok_empty, why_empty = pcall(function()
		return run:tool("context_compact", { summary = "   " })
	end)
	t.equal(ok_empty, false)
	t.equal(why_empty, "summary must not be empty")
	local ok_neg, why_neg = pcall(function()
		return run:tool("context_compact", { summary = "checkpoint", keep_recent_tokens = -1 })
	end)
	t.equal(ok_neg, false)
	t.equal(why_neg, "keep_recent_tokens must be a non-negative integer")
	local ok_none, why_none = pcall(function()
		return run:tool("context_compact", {})
	end)
	t.equal(ok_none, false)
	t.equal(why_none, "context_compact requires summary, replace_calls, or drop_calls")
end)

t.case("context_status surfaces largest_results and surgical context_compact prunes in place", function()
	local run, asked = compacting({}, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 20000, window = 200000 } })
	run:start({ input = "debug test failure" })

	local turn1 = {
		user("debug test failure", 20),
		read("call_log", "build.log", 25),
		{ role = "toolResult", text = string.rep("x", 18000), tokens = 4500, call = "call_log", name = "exec_command", ok = false },
		read("call_img", "shot.png", 15),
		{ role = "toolResult", text = "[image]", tokens = 40, images = 1, call = "call_img", name = "read", ok = true },
		read("call_dead", "wrong.rs", 15),
		{ role = "toolResult", text = string.rep("y", 1200), tokens = 300, call = "call_dead", name = "grep", ok = true },
		{ role = "assistant", text = "inspected", tokens = 15 },
	}
	t.equal(run:rewrite_context(view(turn1, { turn = 1, tokens = 5000, window = 200000 })), nil)
	local status1 = run:tool("context_status", {})
	t.equal(status1.largest_results, {
		{ call_id = "call_log", tool = "exec_command", tokens = 4500 },
		{ call_id = "call_dead", tool = "grep", tokens = 300 },
		{ call_id = "call_img", tool = "read", tokens = 40, images = 1 },
	})

	t.equal(
		run:tool("context_compact", {
			replace_calls = {
				call_log = "Panic at crates/foo/src/lib.rs:42",
				call_img = "Header misaligned by 4px on mobile",
			},
			drop_calls = { "call_dead" },
		}),
		{
			scheduled = true,
			replace_calls = 2,
			drop_calls = 1,
		}
	)

	local turn2 = {
		turn1[1],
		turn1[2],
		turn1[3],
		turn1[4],
		turn1[5],
		turn1[6],
		turn1[7],
		{
			role = "assistant",
			text = "",
			tokens = 20,
			calls = { { id = "call_prune", name = "context_compact", args = {}, order = {}, json = "{}" } },
		},
		{ role = "toolResult", text = '{"scheduled":true}', tokens = 10, call = "call_prune", name = "context_compact", ok = true },
	}
	local pruned = run:rewrite_context(view(turn2, { turn = 2, tokens = 5030, window = 200000 }))
	t.equal(#asked, 0, "surgical pruning makes no side infer call")
	t.equal(pruned.rewrite.drops_conversation, false, "prefix stays intact")
	t.equal(run.state.compacted, nil, "compacted record untouched by surgical prune")
	t.equal(pruned.rewrite.drop_calls, { "call_dead" })
	t.equal(pruned.rewrite.texts, {
		{ index = 3, text = "[pruned exec_command result]\nPanic at crates/foo/src/lib.rs:42" },
		{ index = 5, text = "[pruned read result]\nHeader misaligned by 4px on mobile" },
	})
	t.equal(pruned.rewrite.says, "Pruned 3 tool results from working context")
	t.equal(pruned.rewrite.body.piece, "stack")

	-- After pruning, none of the pruned calls remain above the heavy/image threshold.
	local status2 = run:tool("context_status", {})
	t.equal(status2.largest_results, nil)
end)

t.property("surgical context_compact never drops the conversation prefix or touches the final message", function(draw)
	local g = t.gen
	local count = draw(g.integers({ min = 1, max = 5 }))
	local run = compacting({}, { settings = { idle = true, reserve_tokens = 100, keep_recent_tokens = 20000, window = 200000 } })
	local messages = { user("start", 10) }
	local replace_calls, drop_calls = {}, {}
	for i = 1, count do
		local id = "c" .. i
		local tok = draw(g.integers({ min = 50, max = 2000 }))
		table.insert(messages, read(id, "f" .. i .. ".rs", 5))
		table.insert(messages, {
			role = "toolResult",
			text = string.rep("z", tok * 4),
			tokens = tok,
			call = id,
			name = "read",
			ok = true,
		})
		if i < count then
			if draw(g.booleans()) then
				replace_calls[id] = "summary for " .. id
			else
				table.insert(drop_calls, id)
			end
		else
			-- Attempt to target even the final message (`c` .. count): must stay protected!
			table.insert(drop_calls, id)
		end
	end
	run:tool("context_compact", {
		replace_calls = next(replace_calls) ~= nil and replace_calls or nil,
		drop_calls = #drop_calls > 0 and drop_calls or nil,
	})
	local out = run:rewrite_context(view(messages, { turn = 1, tokens = 5000, window = 200000 }))
	if count == 1 then
		-- Only the final message existed, which is protected.
		t.equal(out, nil)
	else
		t.equal(out ~= nil, true)
		t.equal(out.rewrite.drops_conversation, false)
		for _, id in ipairs(heiko.values.opt(out.rewrite.drop_calls) or {}) do
			t.equal(id ~= ("c" .. count), true, "final call is never dropped")
		end
		for _, entry in ipairs(heiko.values.opt(out.rewrite.texts) or {}) do
			t.equal(entry.index < #messages, true, "final message is never replaced")
		end
	end
end, { cases = 80 })
