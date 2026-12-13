-- Event batch formatting and hop-counting tests for `heiko-agents-policy` (ADR 0070).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local batch = require("batch")

local function msg_event(id, at, data)
	return { trigger = "inbox", kind = "message", id = id, at = at, data = data }
end

local function batch_text(events)
	return batch.format_batch({ utc_offset = 0, events = events }).message
end

t.case("format_batch writes expected header, lines, span, and heard summary", function()
	local r = t.run({})
	local out = r:agent_policy("format_batch", {
		utc_offset = 0,
		events = {
			{ trigger = "evening", kind = "schedule", id = "evening:100", at = 3661, data = { due = 100 } },
			{ trigger = "evening", kind = "schedule", id = "evening:200", at = 3661, data = { due = 200 } },
			{ trigger = "triage", kind = "command", id = "cmd:1", at = 3720, data = { args = "412" } },
		},
	})
	t.starts_with(out.message, "[events · 3 · 01:01:01–01:02:00]")
	t.equal(out.heard, "heard 3 events: evening, triage")
end)

t.case("hops_of counts chains, resets on non-message events, and reads truncated or artifact hops", function()
	local r = t.run({})
	local function hops(input)
		return r:agent_policy("hops_of", { input = input })
	end

	-- Plain user text resets chain to 1.
	t.equal(hops("hello agent"), { next_hops = 1, max_hops = 8 })

	-- Two messages at hops 2 and 5 -> next_hops = 6.
	t.equal(
		hops(batch_text({
			msg_event("m1", 10, { from = "a", hops = 2, text = "hi" }),
			msg_event("m2", 11, { from = "b", hops = 5, text = "yo" }),
		})),
		{ next_hops = 6, max_hops = 8 }
	)

	-- Mixed with a schedule -> resets to 1.
	t.equal(
		hops(batch_text({
			msg_event("m1", 10, { from = "a", hops = 5, text = "hi" }),
			{ trigger = "hourly", kind = "schedule", id = "h:1", at = 11, data = { due = 11 } },
		})),
		{ next_hops = 1, max_hops = 8 }
	)

	-- Truncated payload still exposes leading `hops`.
	t.equal(
		hops('[events · 1 · 00:00:10]\n- inbox · message · m1 · 00:00:10\n  {"from":"a","hops":4,"text":"very long … (cut: 99999 bytes in all)'),
		{ next_hops = 5, max_hops = 8 }
	)

	-- Artifact payload exposes `hops` inside `head`.
	t.equal(
		hops(batch_text({
			msg_event("m1", 10, { artifact = "art-1", bytes = 90000, head = '{"from":"a","hops":3,"text":"abc' }),
		})),
		{ next_hops = 4, max_hops = 8 }
	)

	-- Missing hops fails closed at MAX_HOPS + 1.
	t.equal(
		hops('[events · 1 · 00:00:10]\n- inbox · message · m1 · 00:00:10\n  {"from":"a","text":"no hops"}'),
		{ next_hops = 9, max_hops = 8 }
	)
end)

t.property("field sanitization removes all newlines and ` · ` separators", function(draw)
	local raw = draw(g.text({ max = 60 }))
	local cleaned = batch.field(raw)
	t.equal(string.find(cleaned, "\n", 1, true), nil)
	t.equal(string.find(cleaned, "\r", 1, true), nil)
	t.equal(string.find(" " .. cleaned .. " ", " · ", 1, true), nil)
end, { cases = 60 })

t.property("hops_of on pure message batches always returns max(hops) + 1", function(draw)
	local n = draw(g.integers({ min = 1, max = 5 }))
	local events = {}
	local max_h = 0
	for i = 1, n do
		local h = draw(g.integers({ min = 1, max = 12 }))
		if h > max_h then
			max_h = h
		end
		table.insert(events, msg_event("m" .. tostring(i), 100 + i, { from = "peer", hops = h, text = "msg" }))
	end
	local check = batch.hops_of(batch_text(events))
	t.equal(check.next_hops, max_h + 1)
	t.equal(check.max_hops, batch.MAX_HOPS)
end, { cases = 50 })
