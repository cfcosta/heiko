local t = require("heiko").test

t.case("wakes only on failed or timed-out workflow runs", function()
	local agent = t.agent({})
	local snapshot = {
		repo = "acme/widgets",
		runs = {
			{ id = 100, name = "CI", branch = "main", sha = "aaa", conclusion = "success", url = "https://github.com/acme/widgets/actions/runs/100" },
			{ id = 101, name = "CI", branch = "main", sha = "bbb", conclusion = "failure", url = "https://github.com/acme/widgets/actions/runs/101" },
		},
	}
	t.equal(#agent:poll("ci", { repo = "acme/widgets", runs = {} }), 0)
	local events = agent:poll("ci", snapshot)
	t.equal(#events, 1)
	t.equal(events[1].id, "ci:101")
	t.equal(events[1].data.conclusion, "failure")
end)
