local t = require("heiko").test

t.case("projects open labeled issues by number", function()
	local agent = t.agent({})
	local snapshot = {
		repo = "acme/widgets",
		issues = {
			{ number = 17, title = "Login timeout", author = "alice", url = "https://github.com/acme/widgets/issues/17" },
		},
	}
	t.equal(#agent:poll("triage", { repo = "acme/widgets", issues = {} }), 0)
	local events = agent:poll("triage", snapshot)
	t.equal(#events, 1)
	t.equal(events[1].id, "triage:17")
	t.equal(events[1].data.title, "Login timeout")
end)
