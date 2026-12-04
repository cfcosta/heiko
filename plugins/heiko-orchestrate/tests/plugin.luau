local heiko = require("heiko")
local t = heiko.test

t.case("only a run that leads its work receives orchestration context", function()
	local main = t.run({ kind = "main" })
	local out = main:start({ input = "build the feature" })
	t.equal(type(out), "table")
	t.equal(#out.context, 1)
	t.equal(string.find(out.context[1], "work as an orchestrator", 1, true) ~= nil, true)
	t.equal(string.find(out.context[1], "Handle simple requests directly", 1, true) ~= nil, true)
	t.equal(heiko.values.opt(out.instructions), nil, "must stay out of instructions to preserve shared prompt cache")
	-- Resuming main does not re-inject the orchestration prompt until a
	-- conversation-dropping compaction clears it.
	t.equal(main:start({ input = "follow up" }), nil, "resume does not duplicate orchestration context")
	main:rewritten({ plugin = "compaction", before = 10, after = 2, drops_conversation = false })
	t.equal(main:start({ input = "pruned only" }), nil, "non-dropping rewrite keeps orchestration context")
	main:rewritten({ plugin = "compaction", before = 10, after = 2, drops_conversation = true })
	local after = main:start({ input = "after summary" })
	t.equal(type(after), "table")
	t.equal(#after.context, 1)

	for _, kind in ipairs({ "chat", "sub_agent" }) do
		local other = t.run({ kind = kind })
		t.equal(other:start({ input = "hello" }), nil, kind .. " gets no orchestration context")
	end

	-- A chat forked from main inherits main's model (and transcript prefix)
	-- and gets a one-time reminder not to call `spawn`.
	local forked = t.run({ kind = "chat", state = main.state })
	local note = forked:start({ input = "work on this issue" })
	t.equal(type(note), "table")
	t.equal(#note.context, 1)
	t.equal(string.find(note.context[1], "no longer leads it", 1, true) ~= nil, true)
	t.equal(string.find(note.context[1], "do not call `spawn`", 1, true) ~= nil, true)
	t.equal(forked:start({ input = "next turn" }), nil, "reminder is sent once")
end)

t.property("forked runs get a one-time non-main reminder and standalone runs get none", function(draw)
	local g = t.gen
	local kind = draw(g.sampled_from({ "chat", "sub_agent" }))
	local from_main = draw(g.booleans())
	local turns = draw(g.integers({ min = 1, max = 4 }))
	local state = nil
	if from_main then
		local main = t.run({ kind = "main" })
		local out = main:start({ input = "lead" })
		t.equal(#out.context, 1)
		state = main.state
	end
	local child = t.run({ kind = kind, state = state })
	for turn = 1, turns do
		local out = child:start({ input = "turn " .. turn })
		if from_main and turn == 1 then
			t.equal(type(out), "table")
			t.equal(#out.context, 1)
			t.equal(string.find(out.context[1], "do not call `spawn`", 1, true) ~= nil, true)
		else
			t.equal(out, nil)
		end
	end
end, { cases = 100 })

t.property("main only re-emits orchestration context after a conversation-dropping rewrite", function(draw)
	local g = t.gen
	local main = t.run({ kind = "main" })
	local steps = draw(g.integers({ min = 1, max = 6 }))
	local needs_context = true
	for n = 1, steps do
		local out = main:start({ input = "step " .. n })
		if needs_context then
			t.equal(type(out), "table")
			t.equal(#out.context, 1)
			needs_context = false
		else
			t.equal(out, nil)
		end
		if draw(g.booleans()) then
			local drops = draw(g.booleans())
			main:rewritten({ plugin = "compaction", before = 10, after = 2, drops_conversation = drops })
			if drops then
				needs_context = true
			end
		end
	end
end, { cases = 100 })

t.case("fills heiko.sub-agent-policy with concurrency cap and templates", function()
	local plugin = t.load()
	t.equal(plugin.fills, { "heiko.sub-agent-policy" })
	t.equal(plugin.sub_agent_policy.max_running, 8)
	t.equal(string.find(plugin.sub_agent_policy.report_end, "your sub-agents came back", 1, true) ~= nil, true)
	t.equal(
		string.find(plugin.sub_agent_policy.spawn_description_template, "{max_running}", 1, true) ~= nil,
		true
	)
	t.equal(
		string.find(plugin.sub_agent_policy.title_description, "3-6 word title", 1, true) ~= nil,
		true
	)
end)
