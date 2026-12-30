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

local function settings_with(overrides)
	local out = table.clone(SETTINGS)
	for key, value in pairs(overrides or {}) do
		out[key] = value
	end
	return out
end

local function user(text, tokens, source)
	return { role = "user", text = text, tokens = tokens or 1, source = source or "person" }
end

local function assistant(text, tokens)
	return { role = "assistant", text = text, tokens = tokens or 1 }
end

local function read(id, path, tokens)
	return {
		role = "assistant",
		text = "",
		tokens = tokens or 1,
		calls = { { id = id, name = "read", args = { path = path }, order = { "path" }, json = '{"path":"' .. path .. '"}' } },
	}
end

local function tool_call(id, name, args, order, tokens)
	return {
		role = "assistant",
		text = "",
		tokens = tokens or 1,
		calls = { { id = id, name = name, args = args or {}, order = order or {}, json = "{}" } },
	}
end

local function result(id, text, extra)
	local out = { role = "toolResult", text = text, tokens = 1, call = id, name = "read", ok = true }
	for key, value in pairs(extra or {}) do
		out[key] = value
	end
	return out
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
	t.starts_with(summary.task, "<conversation>\n[User]: go", summary.task)
	t.contains(summary.task, 'read(path="src/lib.rs")')
	t.equal(string.find(summary.task, "and then this", 1, true), nil)
	t.ends_with(summary.task, compaction.SUMMARIZATION_PROMPT)
	-- The summary goes first, then the message kept.
	t.equal(rewrite.rewrite.keep, { 4 })
	t.equal(#rewrite.rewrite.insert, 1)
	local opening = rewrite.rewrite.insert[1]
	t.equal(opening.before, 4)
	t.starts_with(opening.text, compaction.SUMMARY_PREFIX)
	t.contains(opening.text, "## Goal\nship it")
	t.contains(opening.text, "<read-files>\nsrc/lib.rs\n</read-files>")
	t.equal(rewrite.rewrite.drops_conversation, true)
	local record = run.state.compacted
	t.equal(record.tokens_before, 5010)
	t.equal(record.read_files, { "src/lib.rs" })
	t.equal(rewrite.rewrite.details, record)
	t.equal(rewrite.rewrite.says, "Summarized the conversation so far")
	t.equal(rewrite.rewrite.body.piece, "stack")
	t.equal(rewrite.rewrite.body.children[1], { piece = "prose", markdown = "## Goal\nship it" })
	t.equal(rewrite.rewrite.body.children[2], { piece = "rule" })
	t.equal(rewrite.rewrite.body.children[3], {
		piece = "details",
		rows = {
			{
				label = "Read",
				value = {
					piece = "row",
					children = { { piece = "mono", text = "src/lib.rs" } },
				},
			},
		},
	})
	t.equal(run:view().status.text, "watching the window")
end)

t.case("under the threshold, or with no window, nothing is asked", function()
	local run, asked = compacting({ "s" })
	t.equal(run:rewrite_context(view(first_run(), { tokens = 900 })), nil)
	local open, nothing = compacting({ "s" }, { settings = settings_with({ window = 0 }) })
	t.equal(open:rewrite_context(view(first_run(), { tokens = 10 ^ 9 })), nil)
	t.equal(#asked + #nothing, 0)
	-- The model's window counts when the settings name none.
	local known, by_model = compacting({ "s" }, { settings = settings_with({ window = 0 }) })
	t.equal(known:rewrite_context(view(first_run(), { tokens = 950, window = 1000 })) ~= nil, true)
	t.equal(#by_model, 1)
end)

t.case("a second compaction updates the first summary and carries its files", function()
	local run, asked = compacting({ "first summary", "second summary" })
	local first = run:rewrite_context(view(first_run()))
	local opening = first.rewrite.insert[1].text
	local second = {
		user(opening, 1, "heiko"),
		user("archive receipt", 1, "context_archive"),
		user("and then this"),
		read("c2", "b.rs"),
		result("c2", "contents of b.rs"),
		user("then finish"),
	}
	local rewrite = run:rewrite_context(view(second, { turn = 2 }))
	local update = asked[2].task
	t.ends_with(update, compaction.UPDATE_SUMMARIZATION_PROMPT)
	t.contains(update, "<previous-summary>\nfirst summary")
	t.equal(string.find(update, compaction.SUMMARY_PREFIX, 1, true), nil, "the summary is not summarized again")
	t.starts_with(update, "<conversation>\n[User]: and then this", update)
	local last = rewrite.rewrite.insert[1].text
	t.contains(last, "second summary")
	t.contains(last, "<read-files>\nb.rs\nsrc/lib.rs\n</read-files>", last)
end)

t.case("an archive receipt alone never triggers another summary", function()
	local run, asked = compacting({ "first summary" })
	local first = run:rewrite_context(view(first_run()))
	local messages = {
		user(first.rewrite.insert[1].text, 1, "heiko"),
		user("archive receipt", 1, "context_archive"),
		user("keep this"),
	}
	t.equal(run:rewrite_context(view(messages, { turn = 2 })), nil)
	t.equal(#asked, 1)
end)

t.case("a transcript another rewrite replaced is summarized afresh", function()
	local run, asked = compacting({ "first summary", "fresh" })
	run:rewrite_context(view(first_run()))
	run:rewrite_context(view({ user("pruned"), user("next") }, { turn = 2 }))
	t.ends_with(asked[2].task, compaction.SUMMARIZATION_PROMPT)
	t.contains(asked[2].task, "[User]: pruned")
end)

t.case("a split turn's start is summarized on its own and merged under the history", function()
	local run, asked = compacting({ "prefix summary" })
	local messages = { user("go"), read("c1", "a.rs", 3), result("c1", "a"), read("c2", "b.rs", 10), result("c2", "b") }
	local rewrite = run:rewrite_context(view(messages))
	-- Keeping 1 token keeps the last call and its result: the cut lands
	-- inside the only turn, whose history is empty.
	t.equal(#asked, 1)
	t.ends_with(asked[1].task, compaction.TURN_PREFIX_SUMMARIZATION_PROMPT)
	t.starts_with(asked[1].task, "# Conversation\n[User]: go")
	t.equal(rewrite.rewrite.keep, { 4, 5 })
	t.contains(rewrite.rewrite.insert[1].text, "No prior history.\n\n---\n\n**Turn Context (split turn):**\n\nprefix summary")
	-- The files of what it summarized: the call kept is not.
	t.contains(rewrite.rewrite.insert[1].text, "<read-files>\na.rs\n</read-files>")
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
	local run, asked = compacting({ "summary" }, { settings = settings_with({ window = 0 }) })
	local rewrite = run:rewrite_context(view(first_run(), { trigger = "overflow", tokens = 3 }))
	t.equal(#asked, 1)
	t.equal(rewrite.rewrite.keep, { 4 })
	local failing = compacting({ { ok = false, error = "cut", reason = "length" } })
	t.equal(
		t.errors(function()
			return failing:rewrite_context(view(first_run(), { trigger = "overflow" }))
		end),
		"Summarization failed: generation hit the token cap and the summary is incomplete"
	)
	t.equal(failing.state.compacted, nil)
end)

t.case("an idle chat is summarized in its own conversation", function()
	local run, asked = compacting({ "## Goal\nidle summary", "## Goal\nupdated" })
	local messages = { user("go"), assistant("first"), user("and then this"), assistant("done") }
	local rewrite = run:rewrite_context(view(messages, { trigger = "idle" }))
	t.equal(#asked, 1)
	-- What it drops goes first, as it was sent: all but the reply kept.
	t.equal(asked[1].conversation, 3)
	t.equal(asked[1].instructions, nil)
	t.equal(asked[1].task, compaction.in_context_request(false))
	t.equal(rewrite.rewrite.keep, { 4 })
	t.equal(rewrite.rewrite.says, "Compacted while idle")
	t.contains(rewrite.rewrite.insert[1].text, "idle summary")
	-- The next one updates the summary the conversation opens with.
	local next = { user(rewrite.rewrite.insert[1].text, 1, "heiko"), assistant("done"), user("next"), assistant("again") }
	run:rewrite_context(view(next, { trigger = "idle" }))
	t.equal(asked[2].task, compaction.in_context_request(true))
	t.equal(asked[2].conversation, 3)
end)

t.case("with idle compaction off, an idle chat is left as it is", function()
	local run, asked = compacting({ "s" }, { settings = settings_with({ idle = false }) })
	t.equal(run:rewrite_context(view(first_run(), { trigger = "idle" })), nil)
	t.equal(#asked, 0)
end)

t.case("a cut that keeps everything asks nothing", function()
	local run, asked = compacting({ "s" }, { settings = settings_with({ keep_recent_tokens = 10 ^ 6 }) })
	t.equal(run:rewrite_context(view(first_run())), nil)
	t.equal(#asked, 0)
end)

t.case("its settings pane switches idle compaction and pass 1 elision", function()
	local run = compacting({})
	local pane = run:settings_view(SETTINGS)
	t.equal(pane.children[1].piece, "toggle")
	t.equal(pane.children[1].key, "idle")
	t.equal(pane.children[1].label, "Compact idle chats")
	t.equal(pane.children[2].piece, "toggle")
	t.equal(pane.children[2].key, "elide_enabled")
	t.equal(pane.children[2].label, "Elide old tool outputs first")
	t.equal(t.load().settings.default.idle, true)
	t.equal(t.load().settings.default.elide_enabled, true)
	t.equal(t.load().settings.default.elide_tool_output_chars, 2048)
end)

t.case("pass 1 elides large stale tool outputs and skips infer when below threshold", function()
	local run, asked = compacting({ "## Goal\nshould not be called" })
	local big = "START\n" .. string.rep("payload line\n", 300) .. "END"
	local messages = {
		user("inspect", 5),
		read("c1", "src/big.rs", 5),
		result("c1", big, { tokens = math.ceil(#big / 4) }),
		user("continue", 5),
	}
	-- Threshold is 1000 - 100 = 900. View is at 1200 tokens; eliding ~1000
	-- tokens brings it well below 900 without calling the model.
	local rewrite = run:rewrite_context(view(messages, { tokens = 1200 }))
	t.equal(#asked, 0, "LLM summarize must be skipped when Pass 1 suffices")
	t.equal(rewrite ~= nil, true)
	t.equal(rewrite.rewrite.drops_conversation, false)
	t.equal(rewrite.rewrite.keep, { 1, 2, 3, 4 })
	t.equal(#rewrite.rewrite.texts, 1)
	t.equal(rewrite.rewrite.texts[1].index, 3)
	t.starts_with(rewrite.rewrite.texts[1].text, "[elided tool output: tool=read, call=c1, path=src/big.rs, ")
	t.contains(rewrite.rewrite.texts[1].text, "START")
	t.contains(rewrite.rewrite.texts[1].text, "END")
	t.equal(rewrite.rewrite.details.stage, "elision")
	t.equal(rewrite.rewrite.details.elided_count, 1)
	t.equal(rewrite.rewrite.details.deduplicated_count, 0)
	t.equal(rewrite.rewrite.details.tokens_saved > 0, true)
	t.equal(rewrite.rewrite.details.chars_saved > 0, true)
	t.contains(rewrite.rewrite.says, "Elided 1 large tool output")
	local elide_metrics = t.ui.find(rewrite.rewrite.body, "metric")
	t.equal(#elide_metrics, 3)
	t.equal(elide_metrics[1].label, "Tokens saved")
	t.equal(elide_metrics[2].value, "1")
	local elide_details = t.ui.find(rewrite.rewrite.body, "details")
	t.equal(#elide_details, 1)
	t.equal(elide_details[1].rows[1].label, "Stage")
	t.equal(run.state.compacted, nil, "Pass 1 does not clobber Pass 2 summary state")
end)

t.case("pass 1 deduplicates repeated identical file reads and skips infer", function()
	local run, asked = compacting({ "should not be called" })
	local body = string.rep("repeated file contents\n", 60) -- ~1380 chars (< 2048)
	local tokens = math.ceil(#body / 4)
	local messages = {
		user("first", 5),
		read("c1", "src/lib.rs", 5),
		result("c1", body, { tokens = tokens }),
		read("c2", "src/lib.rs", 5),
		result("c2", body, { tokens = tokens }),
		user("next", 5),
	}
	-- View is at 1050 tokens (threshold 900); deduplicating c1 saves ~330
	-- tokens, bringing it below 900 without calling the model.
	local rewrite = run:rewrite_context(view(messages, { tokens = 1050 }))
	t.equal(#asked, 0)
	t.equal(rewrite.rewrite.drops_conversation, false)
	t.equal(#rewrite.rewrite.texts, 1)
	t.equal(rewrite.rewrite.texts[1].index, 3)
	t.equal(rewrite.rewrite.texts[1].text, "[superseded by later read of src/lib.rs]")
	t.equal(rewrite.rewrite.details.deduplicated_count, 1)
	t.equal(rewrite.rewrite.details.elided_count, 0)
	t.contains(rewrite.rewrite.says, "Deduplicated 1 repeated tool output")
end)

t.case("pass 1 leaves recent tail untouched and falls through when tail holds the large output", function()
	local run, asked = compacting({ "## Goal\nsummarized" }, {
		settings = settings_with({ keep_recent_tokens = 1100 }),
	})
	local big = string.rep("recent_data\n", 350) -- ~4200 chars (~1050 tokens)
	local messages = {
		user("old turn", 50),
		assistant("old reply", 50),
		user("new turn", 20),
		read("c1", "src/recent.rs", 20),
		result("c1", big, { tokens = math.ceil(#big / 4) }),
		assistant("analyzing", 20),
	}
	-- Recent tail (1100 tokens) keeps messages 3..6 (1110 tokens), so message 5
	-- (big) is protected; Pass 1 finds nothing to elide in 1..2 and falls
	-- through to Pass 2 summarization.
	local rewrite = run:rewrite_context(view(messages, { tokens = 1200 }))
	t.equal(#asked, 1)
	t.equal(rewrite.rewrite.drops_conversation, true)
	t.equal(rewrite.rewrite.keep, { 3, 4, 5, 6 })
end)

t.case("pass 1 falls through to pass 2 summarize when elision is not enough or on overflow", function()
	local big = string.rep("x", 3000) -- ~750 tokens
	local messages = {
		user("go", 5),
		read("c1", "src/big.rs", 5),
		result("c1", big, { tokens = 750 }),
		user("next", 5),
	}
	-- Tokens = 3000, threshold = 900; eliding ~630 tokens leaves ~2370 > 900,
	-- so Pass 2 summarize runs.
	local run, asked = compacting({ "## Goal\nfull summary" })
	local rewrite = run:rewrite_context(view(messages, { tokens = 3000 }))
	t.equal(#asked, 1)
	t.equal(rewrite.rewrite.drops_conversation, true)
	t.equal(rewrite.rewrite.says, "Summarized the conversation so far")

	-- On overflow, Pass 1 is bypassed even if eliding would drop below window.
	local overflow_run, overflow_asked = compacting({ "## Goal\noverflow summary" })
	local overflow_rewrite = overflow_run:rewrite_context(view(messages, { trigger = "overflow", tokens = 1100 }))
	t.equal(#overflow_asked, 1)
	t.equal(overflow_rewrite.rewrite.drops_conversation, true)
end)

t.case("elide_enabled = false opts out of pass 1 and summarizes immediately", function()
	local run, asked = compacting({ "## Goal\ndirect summary" }, {
		settings = settings_with({ elide_enabled = false }),
	})
	local big = string.rep("x", 4000)
	local messages = {
		user("go", 5),
		read("c1", "src/big.rs", 5),
		result("c1", big, { tokens = 1000 }),
		user("next", 5),
	}
	local rewrite = run:rewrite_context(view(messages, { tokens = 1200 }))
	t.equal(#asked, 1)
	t.equal(rewrite.rewrite.drops_conversation, true)
	t.equal(rewrite.rewrite.says, "Summarized the conversation so far")
end)
