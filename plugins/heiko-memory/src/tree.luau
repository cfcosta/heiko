--!strict
-- Pure OptMem block math, age-decayed timeline cover, non-blocking fallback
-- cover, pending-merge scheduler, and SQLite key layout.
--
-- A block is an aligned power-of-two range `[lo, hi)` of chronological
-- memories (`0 <= lo < hi`), compressed into one line of at most
-- `ENTRY_BYTES` UTF-8 bytes. Blocks of size `<= RAW_MAX` (`16`) compress
-- directly from raw memories so the first four levels suffer no multi-hop
-- summary drift; larger blocks merge their two half-summaries `[lo, mid)`
-- and `[mid, hi)`.
local heiko = require("@heiko")

export type Block = { number }
-- Each width has a high water mark and the exact gaps to recompute.
type Level = { next: number, missing: { [string]: number } }
export type Levels = { [string]: Level }

local M = {}

-- Maximum UTF-8 byte length of a single memory headline or tree summary line.
M.ENTRY_BYTES = 280

-- Blocks up to this many memories compress directly from the raw log entries.
M.RAW_MAX = 16

-- Default reading budgets injected at `start` (`wake`): workspace and user scopes.
M.OWNER_WAKE_LINES = 96
M.USER_WAKE_LINES = 32
M.MIN_WAKE_LINES = 8
M.MAX_WAKE_LINES = 500

-- Parallel `infer_all` batch size when building pending tree blocks in background.
M.NAP_BATCH = 8

-- Zero-padded 10-digit integer key component so lexicographical SQLite B-tree
-- ordering matches integer ordering up to 10^10 entries.
function M.pad_id(n: number): string
	return string.format("%010d", n)
end

function M.log_key(id: number): string
	return `log:{M.pad_id(id)}`
end

function M.tree_key(lo: number, hi: number): string
	local size = hi - lo
	return `tree:{M.pad_id(size)}:{M.pad_id(lo // size)}`
end

function M.block_key(lo: number, hi: number): string
	return if hi - lo == 1 then M.log_key(lo) else M.tree_key(lo, hi)
end

function M.strip_hash(s: string): string
	return if string.sub(s, 1, 1) == "#" then string.sub(s, 2) else s
end

-- Formats `[lo, hi)` as printed in `wake` and accepted by `zoom`: `"42"` for a
-- single memory, `"16-31"` (inclusive endpoints) for a summary block.
function M.format_id(lo: number, hi: number): string
	if hi - lo == 1 then
		return tostring(lo)
	end
	return string.format("%d-%d", lo, hi - 1)
end

-- Whether `[lo, hi)` (`hi - lo >= 2`) is a valid aligned power-of-two block.
function M.is_block(lo: number, hi: number): boolean
	local n = hi - lo
	if n < 2 or lo < 0 then
		return false
	end
	return bit32.band(n, n - 1) == 0 and (lo % n) == 0
end

-- Parses `"<id>"`, `"#<id>"`, `"<lo>-<hi>"`, or `"#<lo>-<hi>"` into `(lo, hi)`
-- half-open `[lo, hi)`, or returns `nil, why`.
-- When `block_only` is true, single-entry ids (`hi - lo == 1`) are rejected.
function M.parse_target(raw: unknown, block_only: boolean?): (number?, number | string)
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
function M.check_headline(text: unknown): (string?, string?)
	if type(text) ~= "string" then
		return nil, "a memory headline must be a string"
	end
	local trimmed: string = heiko.text.trim(text)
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

-- At width s, a block starting at lo can merge if (T - lo) / s >= age.
-- Each merge saves one line. Count all eligible aligned starts per width
-- without allocating the cover or visiting individual notes.
local function lines(T: number, age: number): number
	local n, width = T, 2
	while T / width >= age do
		n -= math.floor(T / width - age) + 1
		width *= 2
	end
	return n
end

-- Spend the line budget on the most recent memories. At age 1 the
-- minimal aligned cover needs one block per set bit of T.
function M.cover(T: number, budget: number): { Block }
	if T <= 0 or budget <= 0 then return {} end
	budget = math.min(T, budget)
	local width, age = 1, 1
	while width * 2 <= T do width *= 2 end
	-- All thresholds are multiples of 1/width since widths are dyadic.
	local step = width
	while step * width >= 1 do
		if lines(T, age + step) <= budget then age += step end
		step /= 2
	end

	local out: { Block } = {}
	local lo = 0
	while lo < T do
		while width > 1 and (T - lo) / width < age do width /= 2 end
		table.insert(out, { lo, lo + width })
		lo += width
	end
	-- Several widths may tie. Split the newest composite blocks first.
	local i = #out
	while #out < budget do
		local b = out[i]
		if b[2] == b[1] + 1 then
			i -= 1
		else
			local mid = (b[1] + b[2]) // 2
			out[i] = { b[1], mid }
			table.insert(out, i + 1, { mid, b[2] })
			i += 1
		end
	end
	return out
end

function M.is_settled(levels: Levels, lo: number, hi: number): boolean
	local size = hi - lo
	if size == 1 then return true end
	local level = levels[tostring(size)]
	local k = lo // size
	return level ~= nil and k < level.next and not level.missing[tostring(k)]
end

-- Forget exactly one path. Other summaries at the same width remain valid.
function M.invalidate(levels: Levels, lo: number, size: number): { Block }
	local removed: { Block } = {}
	while true do
		local k = lo // size
		local start = k * size
		if not M.is_settled(levels, start, start + size) then break end
		levels[tostring(size)].missing[tostring(k)] = k
		table.insert(removed, { start, start + size })
		size *= 2
	end
	return removed
end

-- Walk the cover newest first. Unsettled blocks expand into halves
-- only until the visible suffix is full, even if compression never ran.
function M.resolved_cover(T: number, budget: number, levels: Levels, max_lines: number?): ({ Block }, number)
	local cap = max_lines or math.max(budget * 2, 128)
	local out: { Block } = {}
	local function expand(lo: number, hi: number)
		if #out >= cap then return end
		if M.is_settled(levels, lo, hi) then
			table.insert(out, { lo, hi })
		else
			local mid = (lo + hi) // 2
			expand(mid, hi)
			expand(lo, mid)
		end
	end
	local ideal = M.cover(T, budget)
	for i = #ideal, 1, -1 do
		if #out >= cap then break end
		expand(ideal[i][1], ideal[i][2])
	end
	for i = 1, #out // 2 do
		local j = #out + 1 - i
		out[i], out[j] = out[j], out[i]
	end
	return out, if #out > 0 then out[1][1] else 0
end

-- Work at the first incomplete width so all child summaries exist.
-- Fill holes before starting new blocks.
function M.pending(T: number, levels: Levels, cap: number): { Block }
	local size = 2
	local pending: { Block } = {}
	while size <= T do
		local level = levels[tostring(size)]
		local first = if level then level.next else 0
		if level then
			for _, k in level.missing do
				table.insert(pending, { k * size, (k + 1) * size })
				if #pending == cap then break end
			end
		end
		for k = first, math.min(T // size, first + cap - #pending) - 1 do
			table.insert(pending, { k * size, (k + 1) * size })
		end
		if #pending > 0 then return pending end
		size *= 2
	end
	return pending
end

-- Record all attempts in order, including failures, so a missing answer
-- cannot discard a successful sibling or prematurely unlock a parent.
function M.finish(levels: Levels, lo: number, hi: number, built: boolean)
	local size = hi - lo
	local key = tostring(size)
	local level: Level = levels[key] or { next = 0, missing = {} }
	local k = lo // size
	level.next = math.max(level.next, k + 1)
	if built then
		level.missing[tostring(k)] = nil
	else
		level.missing[tostring(k)] = k
	end
	levels[key] = level
end

return M
