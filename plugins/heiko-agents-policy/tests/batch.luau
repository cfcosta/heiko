-- Event batch formatting and hop-counting tests for `heiko-agents-policy` (ADR 0070).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local batch = require("batch")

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
	t.equal(
		string.sub(out.message, 1, #"[events · 3 · 01:01:01–01:02:00]"),
		"[events · 3 · 01:01:01–01:02:00]"
	)
	t.equal(out.heard, "heard 3 events: evening, triage")
end)

t.case("hops_of counts chains, resets on non-message events, and reads truncated or artifact hops", function()
	local r = t.run({})
	-- Plain user text resets chain to 1.
	t.equal(r:agent_policy("hops_of", { input = "hello agent" }), { next_hops = 1, max_hops = 8 })

	-- Two messages at hops 2 and 5 -> next_hops = 6.
	local msg = batch.format_batch({
		utc_offset = 0,
		events = {
			{ trigger = "inbox", kind = "message", id = "m1", at = 10, data = { from = "a", hops = 2, text = "hi" } },
			{ trigger = "inbox", kind = "message", id = "m2", at = 11, data = { from = "b", hops = 5, text = "yo" } },
		},
	}).message
	t.equal(r:agent_policy("hops_of", { input = msg }), { next_hops = 6, max_hops = 8 })

	-- Mixed with a schedule -> resets to 1.
	local mixed = batch.format_batch({
		utc_offset = 0,
		events = {
			{ trigger = "inbox", kind = "message", id = "m1", at = 10, data = { from = "a", hops = 5, text = "hi" } },
			{ trigger = "hourly", kind = "schedule", id = "h:1", at = 11, data = { due = 11 } },
		},
	}).message
	t.equal(r:agent_policy("hops_of", { input = mixed }), { next_hops = 1, max_hops = 8 })

	-- Truncated payload still exposes leading `hops`.
	local cut = '[events · 1 · 00:00:10]\n- inbox · message · m1 · 00:00:10\n  {"from":"a","hops":4,"text":"very long … (cut: 99999 bytes in all)'
	t.equal(r:agent_policy("hops_of", { input = cut }), { next_hops = 5, max_hops = 8 })

	-- Artifact payload exposes `hops` inside `head`.
	local artifact = batch.format_batch({
		utc_offset = 0,
		events = {
			{
				trigger = "inbox",
				kind = "message",
				id = "m1",
				at = 10,
				data = { artifact = "art-1", bytes = 90000, head = '{"from":"a","hops":3,"text":"abc' },
			},
		},
	}).message
	t.equal(r:agent_policy("hops_of", { input = artifact }), { next_hops = 4, max_hops = 8 })

	-- Missing hops fails closed at MAX_HOPS + 1.
	local missing = '[events · 1 · 00:00:10]\n- inbox · message · m1 · 00:00:10\n  {"from":"a","text":"no hops"}'
	t.equal(r:agent_policy("hops_of", { input = missing }), { next_hops = 9, max_hops = 8 })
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
		table.insert(events, {
			trigger = "inbox",
			kind = "message",
			id = "m" .. tostring(i),
			at = 100 + i,
			data = { from = "peer", hops = h, text = "msg" },
		})
	end
	local formatted = batch.format_batch({ utc_offset = 0, events = events })
	local check = batch.hops_of(formatted.message)
	t.equal(check.next_hops, max_h + 1)
	t.equal(check.max_hops, batch.MAX_HOPS)
end, { cases = 50 })
