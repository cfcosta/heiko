local heiko = require("heiko")
local t = heiko.test

t.case("every run but a sub-agent leads its work and is told so once", function()
	local main = t.run({ kind = "chat" })
	local out = main:start({ input = "build the feature" })
	t.equal(type(out), "table")
	t.equal(#out.context, 1)
	t.equal(string.find(out.context[1], "Sub-agent mechanics (`spawn`)", 1, true) ~= nil, true)
	t.equal(string.find(out.context[1], "isolated snapshot", 1, true) ~= nil, true)
	t.equal(string.find(out.context[1], "$", 1, true), nil, "never includes dollar amounts")
	t.equal(heiko.values.opt(out.instructions), nil, "must stay out of instructions to preserve shared prompt cache")
	-- Resuming does not re-inject the orchestration prompt until a
	-- conversation-dropping compaction clears it.
	t.equal(main:start({ input = "follow up" }), nil, "resume does not duplicate orchestration context")
	main:rewritten({ plugin = "compaction", before = 10, after = 2, drops_conversation = false })
	t.equal(main:start({ input = "pruned only" }), nil, "non-dropping rewrite keeps orchestration context")
	main:rewritten({ plugin = "compaction", before = 10, after = 2, drops_conversation = true })
	local after = main:start({ input = "after summary" })
	t.equal(type(after), "table")
	t.equal(#after.context, 1)

	-- Another chat leads its work too (ADR 0076); a sub-agent does not
	-- nest.
	local chat = t.run({ kind = "chat" })
	local led = chat:start({ input = "hello" })
	t.equal(type(led), "table")
	t.equal(string.find(led.context[1], "Sub-agent mechanics (`spawn`)", 1, true) ~= nil, true)
	t.equal(t.run({ kind = "sub_agent" }):start({ input = "hello" }), nil, "a sub-agent gets no orchestration context")

	-- A fork carries its parent's note in the conversation it forks: it is
	-- told nothing more, and nothing tells it not to spawn.
	local forked = t.run({ kind = "chat", state = main.state })
	t.equal(forked:start({ input = "work on this issue" }), nil, "a fork is told once, through its parent")
end)

t.property("a run is told to lead once unless it is a sub-agent, forked or not", function(draw)
	local g = t.gen
	local kind = draw(g.sampled_from({ "chat", "sub_agent" }))
	local forked = draw(g.booleans())
	local turns = draw(g.integers({ min = 1, max = 4 }))
	local state = nil
	if forked then
		local parent = t.run({ kind = "chat" })
		t.equal(#parent:start({ input = "lead" }).context, 1)
		state = parent.state
	end
	local run = t.run({ kind = kind, state = state })
	for turn = 1, turns do
		local out = run:start({ input = "turn " .. turn })
		if kind ~= "sub_agent" and not forked and turn == 1 then
			t.equal(type(out), "table")
			t.equal(#out.context, 1)
			t.equal(string.find(out.context[1], "do not call `spawn`", 1, true), nil)
		else
			t.equal(out, nil)
		end
	end
end, { cases = 100 })

t.property("a chat only re-emits orchestration context after a conversation-dropping rewrite", function(draw)
	local g = t.gen
	local main = t.run({ kind = "chat" })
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
	t.equal(string.find(plugin.sub_agent_policy.finished_template, "{meter}", 1, true) ~= nil, true)
	t.equal(string.find(plugin.sub_agent_policy.failed_template, "{meter}", 1, true) ~= nil, true)
	t.equal(
		string.find(plugin.sub_agent_policy.spawn_description_template, "{max_running}", 1, true) ~= nil,
		true
	)
	t.equal(
		string.find(plugin.sub_agent_policy.title_description, "3-6 word title", 1, true) ~= nil,
		true
	)
end)
