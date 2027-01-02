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
	local items = agent:items("ci", snapshot)
	t.equal(#items, 1)
	t.equal(items[1].id, "101")
	t.equal(items[1].conclusion, "failure")
end)
