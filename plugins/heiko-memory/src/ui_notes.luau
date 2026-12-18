--!strict
-- Memory pages and run transcript marks:
-- - "Wake view": the live age-decayed hierarchical cover (`#a-b` summary
--   blocks and `#i` verbatim recent memories) that the agent starts a run
--   with. Summary blocks open into their child halves and covered entries,
--   with a "Rebuild summary" action (`forget`).
-- - "All memories": every raw memory in chronological reverse order,
--   searchable across `#id`, headline, detail, and tracked file paths.
local heiko = require("@heiko")
local tree = require("./tree")
local ui: any = heiko.ui

export type EntrySource = {
	by: string?,
	model: string?,
	imported: any?,
}

export type MemoryEntry = {
	id: number,
	date: string?,
	text: string?,
	detail: string?,
	files: { string }?,
	stale: string?,
	superseded_by: number?,
	supersedes: number?,
	source: EntrySource?,
	at: number?,
}

export type WakeItem = {
	kind: string,
	id: string,
	lo: number,
	hi: number,
	text: string?,
	at: number?,
	entry: MemoryEntry?,
}

export type WakeView = {
	count: number?,
	items: { WakeItem }?,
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
	text: string?,
	model: string?,
	at: number?,
	settled: boolean?,
	children: { BlockChild }?,
	entries: { MemoryEntry }?,
}

export type PageParams = {
	note: string?,
	project: string?,
	drafts: { [string]: string }?,
}

export type MarkEntry = {
	kind: string,
	memories: number?,
	notes: { { id: any, title: string? } }?,
	calls: { { details: { id: any?, text: string?, title: string? }? } }?,
	message: string?,
}

export type MarkPiece = {
	text: string?,
	tone: string?,
	body: any?,
}

local M = {}

local USER = "user:"

M.SEARCH = "search"
M.TABS = "view"

function M.ago(now: number?, then_: number?): string
	local seconds = math.floor(math.max(0, (now or 0) - (then_ or 0)) / 1000)
	local count: number
	local unit: string
	if seconds < 60 then
		return "just now"
	elseif seconds < 3600 then
		count, unit = seconds // 60, "minute"
	elseif seconds < 86400 then
		count, unit = seconds // 3600, "hour"
	elseif seconds < 2592000 then
		count, unit = seconds // 86400, "day"
	elseif seconds < 31536000 then
		count, unit = seconds // 2592000, "month"
	else
		count, unit = seconds // 31536000, "year"
	end
	return `{heiko.count.plural(count, unit)} ago`
end

local IMPORTED_BY: { [string]: string } = {
	claude_code = "from Claude Code",
	codex = "from Codex",
	antigravity = "from Antigravity",
}

local function by_of(source: EntrySource?): string
	local src: EntrySource = source or {}
	local imported = src.imported
	if type(imported) == "table" and imported ~= json.null then
		return IMPORTED_BY[imported.from] or "imported"
	end
	if src.by == "user" then
		return "from the user"
	elseif src.by == "agent" then
		return "by the agent"
	end
	return "inferred"
end

local function first_sentence(detail: unknown): string?
	if type(detail) ~= "string" or detail == "" then
		return nil
	end
	local line = ""
	for _, raw in heiko.text.lines(detail) do
		local trimmed: string = heiko.text.trim(raw)
		if trimmed ~= "" then
			line = (string.gsub(trimmed, "`", ""))
			break
		end
	end
	if line == "" then
		return nil
	end
	local stop = string.find(line, ". ", 1, true)
	local short = if stop ~= nil then string.sub(line, 1, stop) else line
	return heiko.text.cut(short, 160)
end

local function entry_subtext(entry: MemoryEntry): string?
	if entry.stale ~= nil then
		return `May be stale: {entry.stale}`
	end
	if entry.superseded_by ~= nil then
		return `Superseded by #{entry.superseded_by}`
	end
	local sentence = first_sentence(entry.detail)
	if sentence ~= nil and sentence ~= entry.text then
		return sentence
	end
	if entry.files ~= nil and #entry.files > 0 then
		return table.concat(entry.files, " · ")
	end
	return nil
end

local function entry_matches(entry: MemoryEntry, q: string): boolean
	if q == "" then
		return true
	end
	local id_str = `#{entry.id}`
	if string.find(id_str, q, 1, true) ~= nil then
		return true
	end
	if string.find(unicode.lowercase(entry.text or ""), q, 1, true) ~= nil then
		return true
	end
	if entry.detail ~= nil and string.find(unicode.lowercase(entry.detail), q, 1, true) ~= nil then
		return true
	end
	if entry.date ~= nil and string.find(string.lower(entry.date), q, 1, true) ~= nil then
		return true
	end
	for _, path in entry.files or {} do
		if string.find(string.lower(path), q, 1, true) ~= nil then
			return true
		end
	end
	return false
end

local function block_matches(item: WakeItem, q: string): boolean
	if q == "" then
		return true
	end
	if string.find(`#{item.id}`, q, 1, true) ~= nil then
		return true
	end
	return string.find(unicode.lowercase(item.text or ""), q, 1, true) ~= nil
end

local function entry_row(entry: MemoryEntry, now: number): any
	local head: { any } = {
		ui.link(`#{entry.id} · {entry.text or ""}`, "notes", {
			params = { note = tostring(entry.id) },
		}),
	}
	if entry.stale ~= nil then
		table.insert(head, ui.pill("stale") :: any)
	elseif entry.superseded_by ~= nil then
		table.insert(head, ui.pill("superseded") :: any)
	end
	table.insert(head, ui.spacer() :: any)
	local files_count = if entry.files ~= nil then #entry.files else 0
	if files_count > 0 then
		table.insert(head, ui.toned(heiko.count.plural(files_count, "file"), "neutral") :: any)
	end
	local age: string? = if entry.at ~= nil then M.ago(now, entry.at) else entry.date
	if age ~= nil then
		table.insert(head, ui.toned(age, "neutral") :: any)
	end
	local children: { any } = { ui.row(head) }
	local subtext = entry_subtext(entry)
	if subtext ~= nil and subtext ~= "" then
		table.insert(children, ui.toned(subtext, "neutral") :: any)
	end
	return ui.card(children)
end

local function block_row(item: WakeItem, now: number): any
	local span = item.hi - item.lo
	local head: { any } = {
		ui.link(`#{item.id}`, "notes", {
			params = { note = item.id },
		}),
		ui.spacer(),
		ui.toned(heiko.count.plural(span, "memory", "memories"), "neutral"),
	}
	if item.at ~= nil then
		table.insert(head, ui.toned(M.ago(now, item.at), "neutral") :: any)
	end
	local children: { any } = { ui.row(head) }
	local summary = (string.gsub(item.text or "", "`", ""))
	if summary ~= "" then
		table.insert(children, ui.toned(summary, "neutral") :: any)
	end
	return ui.card(children)
end

function M.yours(): any
	return ui.header("Your notes")
end

local function link_params(project: string?, note_id: string): { [string]: string }
	if project ~= nil then
		return { note = note_id, project = project }
	end
	return { note = note_id }
end

function M.entry_tree(entry: MemoryEntry, now: number, project: string?): any
	local back_args: { [string]: string } = if project ~= nil
		then { page = "notes", project = project }
		else { page = "notes" }
	local top_bar: { any } = {
		ui.button("All memories", "heiko.open", back_args, "plain", "back", "small"),
		ui.spacer(),
	}
	if entry.stale ~= nil then
		table.insert(top_bar, ui.pill("stale") :: any)
	end
	if entry.superseded_by ~= nil then
		table.insert(top_bar, ui.pill("superseded") :: any)
	end
	local src: EntrySource = entry.source or {}
	table.insert(top_bar, ui.toned(by_of(src), "neutral") :: any)
	if src.model ~= nil then
		table.insert(top_bar, ui.num(src.model) :: any)
	end
	if entry.at ~= nil then
		table.insert(top_bar, ui.num(M.ago(now, entry.at)) :: any)
	end

	local article: { any } = {}
	if entry.stale ~= nil then
		table.insert(article, ui.toned(`May be stale: {entry.stale}.`, "warn") :: any)
	end
	local function add_ref(label: string, id: number?): ()
		if id ~= nil then
			table.insert(
				article,
				ui.row({
					ui.toned(label, "neutral"),
					ui.link(`#{id}`, "notes", {
						params = link_params(project, tostring(id)),
					}),
				}) :: any
			)
		end
	end
	add_ref("Superseded by", entry.superseded_by)
	add_ref("Supersedes", entry.supersedes)
	table.insert(article, ui.title(entry.text or "") :: any)
	if entry.detail ~= nil and heiko.text.trim(entry.detail) ~= "" then
		table.insert(article, ui.rule() :: any)
		table.insert(article, ui.markdown(heiko.text.trim(entry.detail)) :: any)
	end
	table.insert(article, ui.rule() :: any)
	local foot: { any } = {}
	for _, p in entry.files or {} do
		table.insert(foot, ui.pill(p, true) :: any)
	end
	if #foot > 0 then
		table.insert(foot, ui.spacer() :: any)
	end
	local stamp = `#{entry.id}`
	if entry.date ~= nil and entry.date ~= "" then
		stamp ..= ` · {entry.date}`
	end
	table.insert(foot, ui.toned(stamp, "neutral", true) :: any)
	table.insert(article, ui.row(foot) :: any)

	return ui.stack({
		ui.row(top_bar),
		ui.card(article),
	})
end

function M.block_tree(block: BlockDetail, now: number, project: string?): any
	local back_args: { [string]: string } = if project ~= nil
		then { page = "notes", project = project }
		else { page = "notes" }
	local span = block.hi - block.lo
	local top_bar: { any } = {
		ui.button("Wake view", "heiko.open", back_args, "plain", "back", "small"),
		ui.spacer(),
		ui.toned(heiko.count.plural(span, "memory", "memories"), "neutral"),
	}
	if block.model ~= nil then
		table.insert(top_bar, ui.num(block.model) :: any)
	end
	if block.at ~= nil then
		table.insert(top_bar, ui.num(M.ago(now, block.at)) :: any)
	end
	if block.settled then
		local forget_args: { [string]: string } = if project == nil
			then { id = block.id, scope = "user" }
			else { id = block.id }
		table.insert(top_bar, ui.button("Rebuild summary", "forget", forget_args, "plain", nil, "small") :: any)
	end

	local children: { any } = {
		ui.row(top_bar),
		ui.card({
			ui.title(`#{block.id}`, block.text),
		}),
	}

	local block_children = block.children or {}
	if #block_children > 0 and span > 2 then
		local child_rows: { any } = {}
		for _, child in block_children do
			local bare_id = string.gsub(child.id, "^user:", "")
			local summary = child.summary
				or (if child.entry ~= nil then child.entry.text else nil)
				or "merging…"
			table.insert(
				child_rows,
				ui.row({
					ui.link(`#{bare_id} · {summary}`, "notes", {
						params = { note = bare_id },
					}),
				}) :: any
			)
		end
		table.insert(children, ui.gap("small") :: any)
		table.insert(children, ui.heading("Halves") :: any)
		table.insert(children, ui.card(child_rows) :: any)
	end

	local block_entries = block.entries or {}
	if #block_entries > 0 then
		local raw_rows: { any } = {}
		for i = #block_entries, 1, -1 do
			table.insert(raw_rows, entry_row(block_entries[i], now) :: any)
		end
		table.insert(children, ui.gap("small") :: any)
		table.insert(children, ui.heading(`Memories in #{block.id}`) :: any)
		table.insert(children, ui.stack(raw_rows) :: any)
	end

	return ui.stack(children)
end

function M.list_tree(
	wake: WakeView,
	entries: { MemoryEntry }?,
	now: number,
	top: { any }?,
	query: string?,
	button: any?
): any
	local q: string = unicode.lowercase(heiko.text.trim(query or ""))
	local head: any = nil
	local rest: { any } = {}
	for _, piece in top or {} do
		if head == nil and piece.piece == "header" then
			head = piece
		else
			table.insert(rest, piece)
		end
	end
	head = head or ui.header("Memory")
	if button ~= nil then
		head.actions = head.actions or array({})
		table.insert(head.actions, button)
	end
	local children: { any } = { head }
	for _, piece in rest do
		table.insert(children, piece)
	end
	if #rest > 0 then
		table.insert(children, ui.gap("small") :: any)
	end

	local wake_rows: { any } = {}
	local wake_items = wake.items or {}
	for i = #wake_items, 1, -1 do
		local item = wake_items[i]
		if item.kind == "entry" and item.entry ~= nil then
			if entry_matches(item.entry, q) then
				table.insert(wake_rows, entry_row(item.entry, now) :: any)
			end
		else
			if block_matches(item, q) then
				table.insert(wake_rows, block_row(item, now) :: any)
			end
		end
	end
	local total_count = wake.count or 0
	if #wake_rows == 0 then
		table.insert(
			wake_rows,
			ui.empty(if total_count == 0 then "No memories yet." else "No wake lines match.") :: any
		)
	end

	local all_rows: { any } = {}
	for _, entry in entries or {} do
		if entry_matches(entry, q) then
			table.insert(all_rows, entry_row(entry, now) :: any)
		end
	end
	if #all_rows == 0 then
		table.insert(
			all_rows,
			ui.empty(if total_count == 0 then "No memories yet." else "No memories match.") :: any
		)
	end

	local tabs: { any } = {
		{ "Wake view", { ui.stack(wake_rows) }, badge = #wake_items, count = #wake_items },
		{ "All memories", { ui.stack(all_rows) }, badge = total_count, count = total_count },
	}
	local search = ui.search(M.SEARCH, { placeholder = "Search memories" })
	table.insert(children, ui.tabs(M.TABS, tabs, { before = { search } }) :: any)
	return ui.stack(children)
end

-- Draws a scope's Memory page: either an opened raw entry (`params.note = "42"`),
-- an opened summary block (`params.note = "0-15"`), or the two-tab list.
function M.page(scope: any, budget: number, now: number, params: PageParams?, top: { any }?, button: any?): any
	local p: PageParams = params or {}
	if scope == nil then
		return M.list_tree({ count = 0, items = {} }, {}, now, top, "", button)
	end
	if type(p.note) == "string" and p.note ~= "" then
		local lo, hi = tree.parse_target(p.note, false)
		if lo ~= nil and type(hi) == "number" then
			if hi - lo == 1 then
				local entry = scope:get(lo)
				if entry ~= nil then
					return M.entry_tree(entry, now, p.project)
				end
			else
				local meta = scope:meta()
				if lo < meta.count then
					return M.block_tree(scope:block_detail(lo, hi), now, p.project)
				end
			end
		end
	end
	local wake = scope:wake(budget)
	local entries = scope:entries({ limit = 500, reverse = true })
	local drafts = p.drafts or {}
	local query = drafts[M.SEARCH] or ""
	return M.list_tree(wake, entries, now, top, query, button)
end

local function note_link_of(label: string, id: unknown, project: string?): any
	local raw: string = tree.strip_hash(tostring(id or ""))
	local to: { page: string, params: { [string]: string } }? = nil
	if heiko.text.starts_with(raw, USER) then
		to = { page = "notes", params = { note = string.sub(raw, #USER + 1) } }
	elseif raw ~= "" and project ~= nil then
		to = { page = "notes", params = { note = raw, project = project } }
	end
	if to ~= nil then
		return ui.link(label, to.page, { params = to.params })
	end
	return ui.text(label)
end

function M.mark(entry: MarkEntry, project: string?): MarkPiece?
	local title: string
	local links: { any } = {}
	if entry.kind == "recalled" then
		local count = tonumber(entry.memories) or #(entry.notes or {})
		title = `Woke with {heiko.count.plural(count, "memory", "memories")}`
		for _, recalled in entry.notes or {} do
			local label = recalled.title or `#{recalled.id}`
			table.insert(links, note_link_of(label, recalled.id, project) :: any)
		end
	elseif entry.kind == "saved" then
		title = `Saved {heiko.count.plural(#(entry.calls or {}), "memory", "memories")}`
		for _, call in entry.calls or {} do
			local saved = call.details
			if saved ~= nil and (saved.text ~= nil or saved.title ~= nil or saved.id ~= nil) then
				local id_str = tostring(saved.id or "")
				local text = saved.text or saved.title or id_str
				local label = if id_str ~= "" then `#{id_str} · {text}` else text
				table.insert(links, note_link_of(label, id_str, project) :: any)
			end
		end
	elseif entry.kind == "error" then
		return { text = entry.message, tone = "bad" }
	else
		return nil
	end
	return { text = title, body = if #links > 0 then ui.stack(links) else nil }
end

function M.marks(log: { MarkEntry }?, project: string?): { [string]: MarkPiece }
	local out: { [string]: MarkPiece } = {}
	local n = 0
	for _, entry in log or {} do
		local piece = M.mark(entry, project)
		if piece ~= nil then
			out[`m{n}`] = piece
			n += 1
		end
	end
	return out
end

function M.status(count: number?): string?
	if count == nil then
		return nil
	end
	if count == 0 then
		return "no memories yet"
	end
	return heiko.count.plural(count, "memory", "memories")
end

return M
