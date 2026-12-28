--!strict
-- The persisted note, shared by the log, tools and memory pages.
export type EntrySource = {
	by: string?,
	run: string?,
	model: string?,
}

export type Checkout = { id: string, name: string }
export type TrackedFiles = { checkout: Checkout, paths: { string } }

export type MemoryEntry = {
	id: number,
	date: string,
	at: number,
	text: string,
	detail: string?,
	tracked: TrackedFiles?,
	stale: string?,
	supersedes: number?,
	superseded_by: number?,
	source: EntrySource,
	search: string,
}

export type WrittenNote = {
	id: number,
	prefix: string,
	qualified_id: string,
	date: string,
	text: string,
	detail: string?,
	files: { string }?,
	supersedes: number?,
	redacted: number,
}

export type BlockChild = {
	id: string,
	summary: string?,
	entry: MemoryEntry?,
}

export type BlockDetail = {
	id: string,
	lo: number,
	hi: number,
	text: string,
	model: string?,
	at: number?,
	settled: boolean,
	children: { BlockChild },
	entries: { MemoryEntry },
}

export type WakeView = {
	count: number,
	omitted_before: number,
	lines: { string },
}

export type WakeBlock = {
	kind: "block",
	id: string,
	lo: number,
	hi: number,
	text: string,
	at: number?,
}
export type WakeItem = { kind: "entry", entry: MemoryEntry } | WakeBlock
export type Wake = WakeView & { items: { WakeItem } }

export type RecallHit = {
	id: string,
	prefix: string,
	entry: MemoryEntry,
	score: number,
	snippet: string?,
}

export type Page = {
	hits: { RecallHit },
	total: number,
	exact: boolean,
}

local entries = {}
local RRF_K = 60

local function weight(hit: RecallHit): number
	return if hit.entry.superseded_by ~= nil then 0.5 else 1
end

local function better(a: RecallHit, b: RecallHit): boolean
	if a.score ~= b.score then return a.score > b.score end
	if a.prefix ~= b.prefix then return a.prefix < b.prefix end
	return a.entry.id > b.entry.id
end

local function newer(a: RecallHit, b: RecallHit): boolean
	if a.score ~= b.score then return a.score > b.score end
	if a.entry.date ~= b.entry.date then return a.entry.date > b.entry.date end
	if a.entry.id ~= b.entry.id then return a.entry.id > b.entry.id end
	return a.prefix < b.prefix
end

-- Each scope has its own BM25 corpus. Combine their ranks, never their
-- raw scores. Regex results use time alone. Truncate only after merging.
function entries.page(groups: { { RecallHit } }, regex: boolean, limit: number, fetch: number): Page
	local hits: { RecallHit } = {}
	local exact = true
	for _, group in groups do
		if #group == fetch then exact = false end
		if not regex then
			for _, hit in group do hit.score *= weight(hit) end
			if #groups > 1 then
				table.sort(group, better)
				for rank, hit in group do hit.score = weight(hit) / (RRF_K + rank) end
			end
		end
		for _, hit in group do table.insert(hits, hit) end
	end
	table.sort(hits, if regex then newer else better)
	local total = #hits
	while #hits > limit do table.remove(hits) end
	return { hits = hits, total = total, exact = exact }
end

return entries
