-- Pure OptMem block math, age-decayed `cover`, non-blocking `resolved_cover`,
-- and bottom-up `pending_level` batch scheduling (`src/tree.luau`).
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local tree = require("tree")

local function popcount(n)
	local c = 0
	while n > 0 do
		c += (n % 2)
		n //= 2
	end
	return c
end

local function assert_valid_cover(blocks, T, budget)
	if T == 0 or budget == 0 then
		t.equal(#blocks, 0)
		return
	end
	local min_dyadic = popcount(T)
	t.equal(
		#blocks <= math.max(budget, min_dyadic),
		true,
		string.format("cover(%d, %d) had %d blocks (popcount=%d)", T, budget, #blocks, min_dyadic)
	)
	if budget >= min_dyadic then
		t.equal(#blocks <= budget, true, string.format("cover(%d, %d) exceeded budget", T, budget))
	end
	t.equal(blocks[1][1], 0, "cover starts at 0")
	t.equal(blocks[#blocks][2], T, "cover ends at T")
	for i, b in ipairs(blocks) do
		local lo, hi = b[1], b[2]
		t.equal(lo < hi, true, "non-empty block")
		if hi - lo > 1 then
			t.equal(tree.is_block(lo, hi), true, string.format("[%d, %d) is power-of-two aligned", lo, hi))
		end
		if i > 1 then
			t.equal(blocks[i - 1][2], lo, "contiguous tiling")
			t.equal(hi - lo <= blocks[i - 1][2] - blocks[i - 1][1], true, "detail increases monotonically toward present")
		end
	end
end

t.case("cover returns minimal popcount(T) dyadic blocks when budget is below popcount(T)", function()
	-- Found by hegel shrinking (T = 3, budget = 1): [0, 3) needs at least 2 aligned blocks [0, 2) and [2, 3).
	t.equal(tree.cover(3, 1), { { 0, 2 }, { 2, 3 } })
	t.equal(tree.cover(7, 2), { { 0, 4 }, { 4, 6 }, { 6, 7 } })
end)

t.property("cover tiles [0, T) within budget using aligned power-of-two blocks", function(draw)
	local T = draw(g.integers({ min = 0, max = 1200 }))
	local budget = draw(g.integers({ min = 1, max = 128 }))
	local blocks = tree.cover(T, budget)
	assert_valid_cover(blocks, T, budget)
	if T <= budget then
		t.equal(#blocks, T, "under budget shows every memory verbatim")
		for i = 1, T do
			t.equal(blocks[i], { i - 1, i })
		end
	else
		-- Most recent memory is always at the finest resolution budget allows.
		local oldest_size = blocks[1][2] - blocks[1][1]
		local newest_size = blocks[#blocks][2] - blocks[#blocks][1]
		t.equal(newest_size <= oldest_size, true, "present is at least as detailed as oldest history")
	end
end, { cases = 250 })

t.case("a small window over a large uncompressed log is bounded", function()
	local n = 100000000
	local blocks, omitted = tree.resolved_cover(n, 96, {}, 2)
	t.equal(blocks, { { n - 2, n - 1 }, { n - 1, n } })
	t.equal(omitted, n - 2)
end)

t.case("cover matches OptMem boundary and large-scale cases", function()
	t.equal(tree.cover(0, 16), {})
	t.equal(tree.cover(5, 0), {})
	t.equal(tree.cover(1, 1), { { 0, 1 } })
	t.equal(#tree.cover(16, 16), 16)
	-- T = 17, budget = 16 merges the oldest pair [0, 2) and keeps 15 verbatim lines.
	local c17 = tree.cover(17, 16)
	t.equal(#c17, 16)
	t.equal(c17[1], { 0, 2 })
	t.equal(c17[2], { 2, 3 })
	t.equal(c17[16], { 16, 17 })
	-- T = 10000, budget = 96 uses the full budget and keeps recent entries verbatim.
	local c10k = tree.cover(10000, 96)
	assert_valid_cover(c10k, 10000, 96)
	t.equal(#c10k, 96)
	t.equal(c10k[96], { 9999, 10000 })
end)

t.property("resolved_cover never fails when background merges lag behind", function(draw)
	local T = draw(g.integers({ min = 1, max = 300 }))
	local budget = draw(g.integers({ min = 4, max = 48 }))
	local settled_up_to = draw(g.integers({ min = 0, max = T }))
	local levels = {}
	local size = 2
	while size <= settled_up_to do
		levels[tostring(size)] = settled_up_to // size
		size *= 2
	end
	local cap = budget * 2
	local blocks, omitted = tree.resolved_cover(T, budget, levels, cap)
	local full = tree.resolved_cover(T, budget, levels, T)
	local suffix = {}
	for i = math.max(1, #full - cap + 1), #full do table.insert(suffix, full[i]) end
	t.equal(blocks, suffix, "the cap must keep the exact newest blocks")
	t.equal(#blocks > 0, true)
	t.equal(#blocks <= cap, true)
	t.equal(blocks[1][1], omitted)
	t.equal(blocks[#blocks][2], T)
	for i, b in ipairs(blocks) do
		local lo, hi = b[1], b[2]
		if hi - lo > 1 then
			t.equal(tree.is_settled(levels, lo, hi), true, "only settled summary blocks appear")
		end
		if i > 1 then
			t.equal(blocks[i - 1][2], lo, "contiguous from omitted_before to T")
		end
	end
end, { cases = 200 })

t.property("pending_count equals #pending and total tree blocks never exceed T - 1", function(draw)
	local T = draw(g.integers({ min = 0, max = 400 }))
	local levels = {}
	local size = 2
	while size <= T do
		local max_k = T // size
		local have = draw(g.integers({ min = 0, max = max_k }))
		if have > 0 then
			levels[tostring(size)] = have
		end
		size *= 2
	end
	local list = tree.pending(T, levels)
	t.equal(tree.pending_count(T, levels), #list)
	t.equal(#tree.pending(T, {}), math.max(0, T - math.max(1, popcount(T))))
end, { cases = 150 })

t.case("appending 512 memories builds at most 10 blocks on any single step and drains via pending_level", function()
	local levels = {}
	local total_built = 0
	for T = 1, 512 do
		local step_built = 0
		while true do
			local size, batch = tree.pending_level(T, levels, tree.NAP_BATCH)
			if size == nil then
				break
			end
			-- Every block in `batch` has its children already settled.
			if size > tree.RAW_MAX then
				for _, b in ipairs(batch) do
					local mid = (b[1] + b[2]) // 2
					t.equal(tree.is_settled(levels, b[1], mid), true)
					t.equal(tree.is_settled(levels, mid, b[2]), true)
				end
			end
			levels[tostring(size)] = (levels[tostring(size)] or 0) + #batch
			step_built += #batch
			total_built += #batch
		end
		t.equal(step_built <= 9, true, "at most log2(512)=9 blocks settle on one append")
		t.equal(tree.pending_count(T, levels), 0)
	end
	t.equal(total_built, 511)
end)

t.case("parse_target validates single memories and aligned power-of-two ranges", function()
	t.equal({ tree.parse_target("0", false) }, { 0, 1 })
	t.equal({ tree.parse_target("#42", false) }, { 42, 43 })
	t.equal({ tree.parse_target("16-31", false) }, { 16, 32 })
	t.equal({ tree.parse_target("#0-15", true) }, { 0, 16 })

	local lo, err = tree.parse_target("42", true)
	t.equal(lo, nil)
	t.contains(err, "raw memory")

	for _, bad in ipairs({ "", "abc", "1-2", "1-4", "2-5", "0-2", "16-15", "-3" }) do
		local ok_lo = tree.parse_target(bad, false)
		t.equal(ok_lo, nil, "must reject unaligned or malformed target: " .. bad)
	end
end)

t.case("check_headline enforces 1-line and 280 UTF-8 byte ceiling", function()
	t.equal({ tree.check_headline("  crisp claim  ") }, { "crisp claim" })
	t.equal(tree.check_headline(""), nil)
	t.equal(tree.check_headline("   "), nil)
	local nl, nl_err = tree.check_headline("line one\nline two")
	t.equal(nl, nil)
	t.contains(nl_err, "2 lines")

	-- ASCII 280 vs 281 bytes.
	t.equal(tree.check_headline(string.rep("a", 280)), string.rep("a", 280))
	local over, over_err = tree.check_headline(string.rep("a", 281))
	t.equal(over, nil)
	t.contains(over_err, "281 bytes")

	-- Multi-byte UTF-8: `—` is 3 UTF-8 bytes; 93 * 3 = 279 passes, 94 * 3 = 282 fails.
	local ok_utf8 = string.rep("—", 93)
	t.equal(#ok_utf8, 279)
	t.equal(tree.check_headline(ok_utf8), ok_utf8)
	local bad_utf8, utf8_err = tree.check_headline(string.rep("—", 94))
	t.equal(bad_utf8, nil)
	t.contains(utf8_err, "282 bytes")
end)

t.case("padded SQLite keys sort in strict integer order across magnitudes", function()
	t.equal(tree.log_key(0) < tree.log_key(1), true)
	t.equal(tree.log_key(9) < tree.log_key(10), true)
	t.equal(tree.log_key(99) < tree.log_key(100), true)
	t.equal(tree.tree_key(0, 2) < tree.tree_key(2, 4), true)
	t.equal(tree.tree_key(0, 2) < tree.tree_key(0, 16), true)
end)
