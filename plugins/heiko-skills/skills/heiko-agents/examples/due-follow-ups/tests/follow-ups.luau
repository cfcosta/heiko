local t = require("heiko").test

t.case("a quiet morning leaves room for a follow-up added later today", function()
	local agent = t.agent({})
	local records = { { date = "" }, { date = "2026-06-11" } }
	local snapshot = { today = "2026-06-10", data = { records = records } }
	t.equal(agent:notice("followup", snapshot), nil)

	table.insert(records, { date = snapshot.today })
	t.equal(agent:notice("followup", snapshot), "1 customer needs a follow-up. Open Customers and choose Follow-ups.")
end)

t.case("count overdue work immediately and remind once per local day", function()
	local agent = t.agent({})
	local records = { { date = "2026-06-09" }, { date = "2026-06-10" } }
	local snapshot = { today = "2026-06-10", data = { records = records } }
	t.equal(agent:notice("followup", snapshot), "2 customers need a follow-up. Open Customers and choose Follow-ups.")

	records[1].date = "" -- Mark done
	t.equal(agent:notice("followup", snapshot), nil)
	snapshot.today = "2026-06-11"
	t.equal(agent:notice("followup", snapshot), "1 customer needs a follow-up. Open Customers and choose Follow-ups.")
end)
