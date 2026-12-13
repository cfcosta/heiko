-- Pure OptMem block math, age-decayed timeline cover, non-blocking fallback
-- cover, pending-merge scheduler, and SQLite key layout.
--
-- A block is an aligned power-of-two range `[lo, hi)` of chronological
-- memories (`0 <= lo < hi`), compressed into one line of at most
-- `ENTRY_BYTES` UTF-8 bytes. Blocks of size `<= RAW_MAX` (`16`) compress
-- directly from raw memories so the first four levels suffer no multi-hop
-- summary drift; larger blocks merge their two half-summaries `[lo, mid)`
-- and `[mid, hi)`.
local heiko = require("heiko")

local M = {}

-- Maximum UTF-8 byte length of a single memory headline or tree summary line.
M.ENTRY_BYTES = 280

-- Blocks up to this many memories compress directly from the raw log entries.
M.RAW_MAX = 16

-- Default reading budgets injected at `start` (`wake`): project and user scopes.
M.PROJECT_WAKE_LINES = 96
M.USER_WAKE_LINES = 32
M.MIN_WAKE_LINES = 8
M.MAX_WAKE_LINES = 500

-- Parallel `infer_all` batch size when building pending tree blocks in background.
M.NAP_BATCH = 8

-- Zero-padded 10-digit integer key component so lexicographical SQLite B-tree
-- ordering matches integer ordering up to 10^10 entries.
function M.pad_id(n)
	return string.format("%010d", n)
end

function M.log_key(id)
	return "log:" .. M.pad_id(id)
end

function M.tree_key(lo, hi)
	local size = hi - lo
	return "tree:" .. M.pad_id(size) .. ":" .. M.pad_id(lo // size)
end

function M.block_key(lo, hi)
	return (hi - lo == 1) and M.log_key(lo) or M.tree_key(lo, hi)
end

function M.strip_hash(s)
	return string.sub(s, 1, 1) == "#" and string.sub(s, 2) or s
end

-- Formats `[lo, hi)` as printed in `wake` and accepted by `zoom`: `"42"` for a
-- single memory, `"16-31"` (inclusive endpoints) for a summary block.
function M.format_id(lo, hi)
	if hi - lo == 1 then
		return tostring(lo)
	end
	return string.format("%d-%d", lo, hi - 1)
end

-- Whether `[lo, hi)` (`hi - lo >= 2`) is a valid aligned power-of-two block.
function M.is_block(lo, hi)
	local n = hi - lo
	if n < 2 or lo < 0 then
		return false
	end
	return bit32.band(n, n - 1) == 0 and (lo % n) == 0
end

-- Parses `"<id>"`, `"#<id>"`, `"<lo>-<hi>"`, or `"#<lo>-<hi>"` into `(lo, hi)`
-- half-open `[lo, hi)`, or returns `nil, why`.
-- When `block_only` is true, single-entry ids (`hi - lo == 1`) are rejected.
function M.parse_target(raw, block_only)
	if type(raw) ~= "string" then
		return nil, "target id must be a string, such as `42` or `16-31`"
	end
	local s = M.strip_hash(heiko.text.trim(raw))
	local single = string.match(s, "^(%d+)$")
	if single ~= nil then
		if block_only then
			return nil, string.format("%q is a raw memory, not a summary block like `16-31`", raw)
		end
		local id = tonumber(single)
		if id == nil then
			return nil, string.format("%q is not a valid memory id", raw)
		end
		return id, id + 1
	end
	local a, b = string.match(s, "^(%d+)%-(%d+)$")
	if a == nil or b == nil then
		if block_only then
			return nil, string.format("%q is not a block id; pass an aligned range like `16-31`", raw)
		end
		return nil, string.format("%q is not a memory or block id; pass `42` or `16-31`", raw)
	end
	local lo = tonumber(a)
	local hi_inc = tonumber(b)
	if lo == nil or hi_inc == nil or hi_inc < lo then
		return nil, string.format("%q is not a valid block range", raw)
	end
	local hi = hi_inc + 1
	if not M.is_block(lo, hi) then
		return nil, string.format("%s is not an aligned power-of-two block (copy an id from wake, like `16-31`)", s)
	end
	return lo, hi
end

-- Validates a 1-line memory headline or summary line (`<= ENTRY_BYTES` UTF-8
-- bytes, non-empty, no line breaks). Returns `trimmed, nil` or `nil, why`.
function M.check_headline(text)
	if type(text) ~= "string" then
		return nil, "a memory headline must be a string"
	end
	local trimmed = heiko.text.trim(text)
	if trimmed == "" then
		return nil, "empty: a memory headline is one non-empty line of text"
	end
	if string.find(trimmed, "[\n\r]") ~= nil then
		local _, nl = string.gsub(trimmed, "\n", "")
		return nil, string.format("%d lines: a memory headline must be one line (put extra context in `detail`)", nl + 1)
	end
	local bytes = #trimmed
	if bytes > M.ENTRY_BYTES then
		return nil,
			string.format(
				"too long: %d bytes, limit %d UTF-8 bytes (compress the headline and put full prose or commands in `detail`)",
				bytes,
				M.ENTRY_BYTES
			)
	end
	return trimmed, nil
end

-- Tiles `[0, T)` with aligned power-of-two blocks keeping a block whole iff
-- `size <= alpha * (T - lo)` and `hi <= T`.
local function cover_alpha(T, alpha)
	local root = 1
	while root < T do
		root *= 2
	end
	local out = {}
	local stack = { { 0, root } }
	while #stack > 0 do
		local top = table.remove(stack)
		local lo, hi = top[1], top[2]
		if lo < T then
			local size = hi - lo
			if size > 1 and (hi > T or size > alpha * (T - lo)) then
				local mid = (lo + hi) // 2
				table.insert(stack, { mid, hi })
				table.insert(stack, { lo, mid })
			else
				table.insert(out, { lo, hi })
			end
		end
	end
	table.sort(out, function(a, b)
		return a[1] < b[1]
	end)
	return out
end

-- Exact OptMem cover: tiles `[0, T)` with at most `budget` blocks, finest near
-- the present (`T`). Under budget, every memory is verbatim `(i, i + 1)`.
function M.cover(T, budget)
	if T <= 0 or budget <= 0 then
		return {}
	end
	if T <= budget then
		local out = table.create(T)
		for i = 0, T - 1 do
			out[i + 1] = { i, i + 1 }
		end
		return out
	end
	local lo, hi = 0.0, 1.0
	for _ = 1, 60 do
		local mid = (lo + hi) / 2
		if #cover_alpha(T, mid) > budget then
			lo = mid
		else
			hi = mid
		end
	end
	local out = cover_alpha(T, hi)
	-- Power-of-two block sizes can undershoot `budget`; spend remaining lines
	-- splitting the newest composite blocks, where detail matters most.
	while #out < budget do
		local newest_idx = nil
		for i = #out, 1, -1 do
			if out[i][2] - out[i][1] > 1 then
				newest_idx = i
				break
			end
		end
		if newest_idx == nil then
			break
		end
		local b = out[newest_idx]
		local mid = (b[1] + b[2]) // 2
		out[newest_idx] = { b[1], mid }
		table.insert(out, newest_idx + 1, { mid, b[2] })
	end
	return out
end

-- Whether block `[lo, hi)` (`hi - lo >= 2`) is marked settled in `levels`
-- (`levels[tostring(size)] > lo // size`).
function M.is_settled(levels, lo, hi)
	local size = hi - lo
	if size <= 1 then
		return true
	end
	local have = tonumber((levels or {})[tostring(size)]) or 0
	return have > (lo // size)
end

-- Non-blocking harness-native cover: starts from `cover(T, budget)` and
-- recursively expands any summary block whose background `nap` merge has not
-- settled yet into its settled children or raw log lines. Caps pathological
-- unmerged-import bursts at `max_lines` (default `max(budget * 2, 128)`),
-- keeping the newest lines plus `omitted_before` count so `start` never fails.
function M.resolved_cover(T, budget, levels, max_lines)
	local ideal = M.cover(T, budget)
	if #ideal == 0 then
		return {}, 0
	end
	local out = {}
	local function expand(lo, hi)
		if lo >= T then
			return
		end
		if hi - lo == 1 or M.is_settled(levels, lo, hi) then
			table.insert(out, { lo, hi })
			return
		end
		local mid = (lo + hi) // 2
		expand(lo, mid)
		expand(mid, hi)
	end
	for _, b in ipairs(ideal) do
		expand(b[1], b[2])
	end
	local cap = max_lines or math.max(budget * 2, 128)
	if #out <= cap then
		return out, 0
	end
	local trimmed = {}
	local start_idx = #out - cap + 1
	local omitted_before = out[start_idx][1]
	for i = start_idx, #out do
		table.insert(trimmed, out[i])
	end
	return trimmed, omitted_before
end

-- How many blocks can be built for `T` memories that `levels` does not yet hold.
function M.pending_count(T, levels)
	local n, size = 0, 2
	levels = levels or {}
	while size <= T do
		local have = tonumber(levels[tostring(size)]) or 0
		n += math.max(0, (T // size) - have)
		size *= 2
	end
	return n
end

-- Lists pending buildable blocks `[lo, hi)`, smallest level first, up to `limit`.
function M.pending(T, levels, limit)
	local todo, size = {}, 2
	levels = levels or {}
	while size <= T do
		local have = tonumber(levels[tostring(size)]) or 0
		for k = have, (T // size) - 1 do
			table.insert(todo, { k * size, (k + 1) * size })
			if limit and #todo >= limit then
				return todo
			end
		end
		size *= 2
	end
	return todo
end

-- Returns `(size, blocks)` for the smallest unfinished tree level `size >= 2`,
-- with up to `max_batch` contiguous blocks ready to merge in parallel. Because
-- every smaller level is already complete, all blocks returned have their inputs
-- (raw log lines for `size <= RAW_MAX`, or two child summaries at `size / 2`)
-- ready immediately.
function M.pending_level(T, levels, max_batch)
	local cap = max_batch or M.NAP_BATCH
	local size = 2
	levels = levels or {}
	while size <= T do
		local have = tonumber(levels[tostring(size)]) or 0
		local want = T // size
		if have < want then
			local blocks = {}
			for k = have, math.min(want - 1, have + cap - 1) do
				table.insert(blocks, { k * size, (k + 1) * size })
			end
			return size, blocks
		end
		size *= 2
	end
	return nil, {}
end

return M
