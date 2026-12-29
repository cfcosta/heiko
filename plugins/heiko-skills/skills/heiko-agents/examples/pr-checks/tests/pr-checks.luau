local t = require("heiko").test

t.case("an already failed check needs no baseline", function()
	local agent = t.agent({})
	local pr = { repo = "acme/widgets", number = 42, state = "open", head_sha = "abc", checks = "failed" }
	t.equal(agent:notice("checks", pr), "Checks failed for acme/widgets#42.")
end)

t.case("report each outcome once per open PR head", function()
	local agent = t.agent({})
	local pr = { repo = "acme/widgets", number = 42, state = "open", head_sha = "abc", checks = "none" }
	t.equal(agent:notice("checks", pr), nil)
	pr.checks = "running"
	t.equal(agent:notice("checks", pr), nil)
	pr.checks = "failed"
	t.equal(agent:notice("checks", pr), "Checks failed for acme/widgets#42.")
	t.equal(agent:notice("checks", pr), nil)
	pr.checks = "passed"
	t.equal(agent:notice("checks", pr), "Checks passed for acme/widgets#42.")
	pr.head_sha = "def"
	t.equal(agent:notice("checks", pr), "Checks passed for acme/widgets#42.")
	pr.state = "closed"
	pr.checks = "failed"
	t.equal(agent:notice("checks", pr), nil)
end)
