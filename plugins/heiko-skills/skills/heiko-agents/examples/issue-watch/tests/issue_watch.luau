local t = require("heiko").test

t.case("projects open labeled issues by number", function()
	local agent = t.agent({})
	local snapshot = {
		repo = "acme/widgets",
		issues = {
			{ number = 17, title = "Login timeout", author = "alice", url = "https://github.com/acme/widgets/issues/17" },
		},
	}
	local items = agent:items("triage", snapshot)
	t.equal(#items, 1)
	t.equal(items[1].id, "17")
	t.equal(items[1].title, "Login timeout")
end)
