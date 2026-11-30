local heiko = require("heiko")
local t = heiko.test

t.case("only main chats receive orchestration context", function()
	local main = t.run({ kind = "main" })
	local out = main:start({ input = "build the feature" })
	t.equal(type(out), "table")
	t.equal(#out.context, 1)
	t.equal(string.find(out.context[1], "lead the work as an orchestrator", 1, true) ~= nil, true)
	t.equal(heiko.values.opt(out.instructions), nil, "must stay out of instructions to preserve shared prompt cache")

	for _, kind in ipairs({ "chat", "sub_agent" }) do
		local other = t.run({ kind = kind })
		t.equal(other:start({ input = "hello" }), nil, kind .. " gets no orchestration context")
	end
end)
