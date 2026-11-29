-- Delivery gating, coalescing window, retry backoff, and daily token cap
-- tests for `heiko-agents-policy` (ADR 0070).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local delivery = require("delivery")

t.case("decide_delivery enforces coalescing window, retry, pause, running, and daily cap", function()
	local r = t.run({})
	local base = {
		now = 1030,
		day = "2026-10-12",
		paused = false,
		running = false,
		retry_at = nil,
		queue_oldest = 1000,
		queue_len = 1,
		used_today = 500,
		daily_cap = 1000,
		extra_today = 0,
		extra_day = nil,
		window_secs = 30,
	}
	local d = r:agent_policy("decide_delivery", base)
	t.equal(d, { deliver = true, status = "waiting", cap_today = 1000, retry_secs = 30 })

	-- Before coalescing window elapses -> wait.
	local early = table.clone(base)
	early.now = 1029
	t.equal(r:agent_policy("decide_delivery", early).deliver, false)

	-- At cap -> refuse delivery and report at_cap, unless extra_today for today raises it.
	local capped = table.clone(base)
	capped.used_today = 1000
	local capped_out = r:agent_policy("decide_delivery", capped)
	t.equal(capped_out.deliver, false)
	t.equal(capped_out.status, "at_cap")

	capped.extra_today = 500
	capped.extra_day = "2026-10-12"
	local raised = r:agent_policy("decide_delivery", capped)
	t.equal(raised.deliver, true)
	t.equal(raised.cap_today, 1500)
	t.equal(raised.status, "waiting")

	-- Yesterday's extra does not apply today.
	capped.extra_day = "2026-10-11"
	local stale = r:agent_policy("decide_delivery", capped)
	t.equal(stale.deliver, false)
	t.equal(stale.cap_today, 1000)
end)

t.property("delivery never fires when paused, running, at cap, empty, or inside window", function(draw)
	local now = draw(g.integers({ min = 1000, max = 5000 }))
	local oldest = draw(g.integers({ min = 1000, max = 5000 }))
	local window_secs = draw(g.integers({ min = 0, max = 300 }))
	local used = draw(g.integers({ min = 0, max = 2000 }))
	local cap = draw(g.integers({ min = 0, max = 2000 }))
	local extra = draw(g.integers({ min = 0, max = 1000 }))
	local same_day = draw(g.booleans())
	local paused = draw(g.booleans())
	local running = draw(g.booleans())
	local queue_len = draw(g.integers({ min = 0, max = 5 }))
	local has_retry = draw(g.booleans())
	local retry_at = if has_retry then draw(g.integers({ min = 1000, max = 5000 })) else nil

	local out = delivery.decide({
		now = now,
		day = "2026-10-12",
		paused = paused,
		running = running,
		retry_at = retry_at,
		queue_oldest = if queue_len > 0 then oldest else nil,
		queue_len = queue_len,
		used_today = used,
		daily_cap = cap,
		extra_today = extra,
		extra_day = if same_day then "2026-10-12" else "2026-10-11",
		window_secs = window_secs,
	})

	local eff_cap = cap + (if same_day then extra else 0)
	t.equal(out.cap_today, eff_cap)
	local expected = queue_len > 0
		and now >= oldest + window_secs
		and (retry_at == nil or now >= retry_at)
		and not paused
		and not running
		and used < eff_cap
	t.equal(out.deliver, expected)
	if paused then
		t.equal(out.status, "paused")
	elseif running then
		t.equal(out.status, "working")
	elseif used >= eff_cap then
		t.equal(out.status, "at_cap")
	else
		t.equal(out.status, "waiting")
	end
end, { cases = 80 })
