-- Unit tests for `save_guard` (GitHub issue #307): pins version-bound save
-- validation, host/destination enforcement, and conditional `store.commit`
-- transitions without modifying `plugin.luau` yet.
local heiko = require("heiko")
local t = heiko.test
local outputs = require("outputs")
local save_guard = require("save_guard")

local REPORT = "reports/latency.md"

t.case("accepts a valid version- and host-bound save request", function()
	local req, why = save_guard.validate({
		run = "r1",
		path = "./" .. REPORT,
		version = 2,
		host = "workstation",
		destination = "~/Downloads",
	}, "workstation")
	t.equal(why, nil)
	t.equal(req, {
		run = "r1",
		path = REPORT,
		version = 2,
		host = "workstation",
		destination = "~/Downloads",
	})
end)

t.case("rejects untrusted destination, wrong host, traversal, and bad version", function()
	local req, why = save_guard.validate({
		run = "r1",
		path = REPORT,
		version = 1,
		host = "workstation",
		destination = "/tmp",
	}, "workstation")
	t.equal(req, nil)
	t.contains(why, "~/Downloads")

	local req2, why2 = save_guard.validate({
		run = "r1",
		path = REPORT,
		version = 1,
		host = "other-host",
	}, "workstation")
	t.equal(req2, nil)
	t.contains(why2, "host")

	local req3, why3 = save_guard.validate({
		run = "r1",
		path = "../secrets.txt",
		version = 1,
		host = "workstation",
	}, "workstation")
	t.equal(req3, nil)
	t.contains(why3, "climbs out")

	local req4, why4 = save_guard.validate({
		run = "r1",
		path = REPORT,
		version = 0,
		host = "workstation",
	}, "workstation")
	t.equal(req4, nil)
	t.contains(why4, "positive integer")
end)

t.case("conditional commit binds exact record and rejects stale version", function()
	local key = outputs.key("r1", REPORT)
	local v1 = outputs.record("r1", REPORT, { id = "b1", size_bytes = 32 }, "Latency", nil, 10, nil)
	local v2 = outputs.record("r1", REPORT, { id = "b2", size_bytes = 64 }, "Latency", nil, 20, v1)

	local req1 = save_guard.validate({
		run = "r1",
		path = REPORT,
		version = 1,
		host = "workstation",
	}, "workstation")

	-- Stale v1 request against v2 record is refused before commit.
	local stale_commit, stale_why = save_guard.conditional_commit(key, v2, "~/Downloads/latency.md", req1)
	t.equal(stale_commit, nil)
	t.contains(stale_why, "newer version")

	-- Matching v1 record produces conditional `expect = { [key] = v1 }`.
	local commit, after = save_guard.conditional_commit(key, v1, "/home/u/Downloads/latency.md", req1)
	t.equal(commit.expect[key], v1)
	t.equal(commit.put[key], after)
	t.equal(after.state, "saved")
	t.equal(after.version, 1)
	t.equal(after.saved, "/home/u/Downloads/latency.md")
end)

t.case("receipt carries exact operation, computer, version, and shown label", function()
	local receipt = save_guard.receipt("op-123", "workstation", 2, "/home/u/Downloads/latency (2).md")
	t.equal(receipt, {
		operation_id = "op-123",
		host = "workstation",
		version = 2,
		saved_label = "~/Downloads/latency (2).md",
	})
end)
