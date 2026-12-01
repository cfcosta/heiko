local heiko = require("heiko")
local t = heiko.test

t.case("only main chats receive orchestration context", function()
	local main = t.run({ kind = "main" })
	local out = main:start({ input = "build the feature" })
	t.equal(type(out), "table")
	t.equal(#out.context, 1)
	t.equal(string.find(out.context[1], "lead the work as an orchestrator", 1, true) ~= nil, true)
	t.equal(string.find(out.context[1], "Handle simple requests directly", 1, true) ~= nil, true)
	t.equal(heiko.values.opt(out.instructions), nil, "must stay out of instructions to preserve shared prompt cache")

	for _, kind in ipairs({ "chat", "sub_agent" }) do
		local other = t.run({ kind = kind })
		t.equal(other:start({ input = "hello" }), nil, kind .. " gets no orchestration context")
	end
end)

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
