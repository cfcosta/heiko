-- Memory pages and run transcript marks:
-- - "Wake view": the live age-decayed hierarchical cover (`#a-b` summary
--   blocks and `#i` verbatim recent memories) that the agent starts a run
--   with. Summary blocks open into their child halves and covered entries,
--   with a "Rebuild summary" action (`forget`).
-- - "All memories": every raw memory in chronological reverse order,
--   searchable across `#id`, headline, detail, and tracked file paths.
local heiko = require("heiko")
local tree = require("tree")
local ui = heiko.ui

local M = {}

local USER = "user:"

M.SEARCH = "search"
M.TABS = "view"

function M.ago(now, then_)
	local seconds = math.floor(math.max(0, (now or 0) - (then_ or 0)) / 1000)
	local count, unit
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
	return heiko.count.plural(count, unit) .. " ago"
end

local IMPORTED_BY = {
	claude_code = "from Claude Code",
	codex = "from Codex",
	antigravity = "from Antigravity",
}

local function by_of(source)
	source = source or {}
	local imported = source.imported
	if type(imported) == "table" and imported ~= json.null then
		return IMPORTED_BY[imported.from] or "imported"
	end
	if source.by == "user" then
		return "from the user"
	elseif source.by == "agent" then
		return "by the agent"
	end
	return "inferred"
end

local function first_sentence(detail)
	if type(detail) ~= "string" or detail == "" then
		return nil
	end
	local line = ""
	for _, raw in ipairs(heiko.text.lines(detail)) do
		local trimmed = heiko.text.trim(raw)
		if trimmed ~= "" then
			line = (string.gsub(trimmed, "`", ""))
			break
		end
	end
	if line == "" then
		return nil
	end
	local stop = string.find(line, ". ", 1, true)
	local short = stop and string.sub(line, 1, stop) or line
	return heiko.text.cut(short, 160)
end

local function entry_subtext(entry)
	if entry.stale ~= nil then
		return "May be stale: " .. entry.stale
	end
	if entry.superseded_by ~= nil then
		return "Superseded by #" .. tostring(entry.superseded_by)
	end
	local sentence = first_sentence(entry.detail)
	if sentence ~= nil and sentence ~= entry.text then
		return sentence
	end
	if entry.files and #entry.files > 0 then
		return table.concat(entry.files, " · ")
	end
	return nil
end

local function entry_matches(entry, q)
	if q == "" then
		return true
	end
	local id_str = "#" .. tostring(entry.id)
	if string.find(id_str, q, 1, true) then
		return true
	end
	if string.find(unicode.lowercase(entry.text or ""), q, 1, true) then
		return true
	end
	if entry.detail and string.find(unicode.lowercase(entry.detail), q, 1, true) then
		return true
	end
	if entry.date and string.find(string.lower(entry.date), q, 1, true) then
		return true
	end
	for _, path in ipairs(entry.files or {}) do
		if string.find(string.lower(path), q, 1, true) then
			return true
		end
	end
	return false
end

local function block_matches(item, q)
	if q == "" then
		return true
	end
	if string.find("#" .. item.id, q, 1, true) then
		return true
	end
	return string.find(unicode.lowercase(item.text or ""), q, 1, true) ~= nil
end

local function entry_row(entry, now)
	local head = {
		ui.link("#" .. tostring(entry.id) .. " · " .. (entry.text or ""), "notes", {
			params = { note = tostring(entry.id) },
		}),
	}
	if entry.stale ~= nil then
		table.insert(head, ui.pill("stale"))
	elseif entry.superseded_by ~= nil then
		table.insert(head, ui.pill("superseded"))
	end
	table.insert(head, ui.spacer())
	local files_count = entry.files and #entry.files or 0
	if files_count > 0 then
		table.insert(head, ui.toned(heiko.count.plural(files_count, "file"), "neutral"))
	end
	local age = entry.at and M.ago(now, entry.at) or entry.date
	if age ~= nil then
		table.insert(head, ui.toned(age, "neutral"))
	end
	local children = { ui.row(head) }
	local subtext = entry_subtext(entry)
	if subtext ~= nil and subtext ~= "" then
		table.insert(children, ui.toned(subtext, "neutral"))
	end
	return ui.card(children)
end

local function block_row(item, now)
	local span = item.hi - item.lo
	local head = {
		ui.link("#" .. item.id, "notes", {
			params = { note = item.id },
		}),
		ui.spacer(),
		ui.toned(heiko.count.plural(span, "memory", "memories"), "neutral"),
	}
	if item.at ~= nil then
		table.insert(head, ui.toned(M.ago(now, item.at), "neutral"))
	end
	local children = { ui.row(head) }
	local summary = (string.gsub(item.text or "", "`", ""))
	if summary ~= "" then
		table.insert(children, ui.toned(summary, "neutral"))
	end
	return ui.card(children)
end

function M.yours()
	return ui.header("Your notes")
end

local function link_params(project, note_id)
	if project ~= nil then
		return { note = note_id, project = project }
	end
	return { note = note_id }
end

function M.entry_tree(entry, now, project)
	local back_args = project and { page = "notes", project = project } or { page = "notes" }
	local top_bar = {
		ui.button("All memories", "heiko.open", back_args, "plain", "back", "small"),
		ui.spacer(),
	}
	if entry.stale ~= nil then
		table.insert(top_bar, ui.pill("stale"))
	end
	if entry.superseded_by ~= nil then
		table.insert(top_bar, ui.pill("superseded"))
	end
	local src = entry.source or {}
	table.insert(top_bar, ui.toned(by_of(src), "neutral"))
	if src.model ~= nil then
		table.insert(top_bar, ui.num(src.model))
	end
	if entry.at ~= nil then
		table.insert(top_bar, ui.num(M.ago(now, entry.at)))
	end

	local article = {}
	if entry.stale ~= nil then
		table.insert(article, ui.toned("May be stale: " .. entry.stale .. ".", "warn"))
	end
	local function add_ref(label, id)
		if id ~= nil then
			table.insert(
				article,
				ui.row({
					ui.toned(label, "neutral"),
					ui.link("#" .. tostring(id), "notes", {
						params = link_params(project, tostring(id)),
					}),
				})
			)
		end
	end
	add_ref("Superseded by", entry.superseded_by)
	add_ref("Supersedes", entry.supersedes)
	table.insert(article, ui.title(entry.text or ""))
	if entry.detail ~= nil and heiko.text.trim(entry.detail) ~= "" then
		table.insert(article, ui.rule())
		table.insert(article, ui.markdown(heiko.text.trim(entry.detail)))
	end
	table.insert(article, ui.rule())
	local foot = {}
	for _, p in ipairs(entry.files or {}) do
		table.insert(foot, ui.pill(p, true))
	end
	if #foot > 0 then
		table.insert(foot, ui.spacer())
	end
	local stamp = "#" .. tostring(entry.id)
	if entry.date ~= nil and entry.date ~= "" then
		stamp ..= " · " .. entry.date
	end
	table.insert(foot, ui.toned(stamp, "neutral", true))
	table.insert(article, ui.row(foot))

	return ui.stack({
		ui.row(top_bar),
		ui.card(article),
	})
end

function M.block_tree(block, now, project)
	local back_args = project and { page = "notes", project = project } or { page = "notes" }
	local span = block.hi - block.lo
	local top_bar = {
		ui.button("Wake view", "heiko.open", back_args, "plain", "back", "small"),
		ui.spacer(),
		ui.toned(heiko.count.plural(span, "memory", "memories"), "neutral"),
	}
	if block.model ~= nil then
		table.insert(top_bar, ui.num(block.model))
	end
	if block.at ~= nil then
		table.insert(top_bar, ui.num(M.ago(now, block.at)))
	end
	if block.settled then
		local forget_args = project == nil and { id = block.id, scope = "user" } or { id = block.id }
		table.insert(top_bar, ui.button("Rebuild summary", "forget", forget_args, "plain", nil, "small"))
	end

	local children = {
		ui.row(top_bar),
		ui.card({
			ui.title("#" .. block.id, block.text),
		}),
	}

	if #(block.children or {}) > 0 and span > 2 then
		local child_rows = {}
		for _, child in ipairs(block.children) do
			local bare_id = string.gsub(child.id, "^user:", "")
			local summary = child.summary or (child.entry and child.entry.text) or "merging…"
			table.insert(
				child_rows,
				ui.row({
					ui.link("#" .. bare_id .. " · " .. summary, "notes", {
						params = { note = bare_id },
					}),
				})
			)
		end
		table.insert(children, ui.gap("small"))
		table.insert(children, ui.heading("Halves"))
		table.insert(children, ui.card(child_rows))
	end

	if #(block.entries or {}) > 0 then
		local raw_rows = {}
		for i = #block.entries, 1, -1 do
			table.insert(raw_rows, entry_row(block.entries[i], now))
		end
		table.insert(children, ui.gap("small"))
		table.insert(children, ui.heading("Memories in #" .. block.id))
		table.insert(children, ui.stack(raw_rows))
	end

	return ui.stack(children)
end

function M.list_tree(wake, entries, now, top, query, button)
	local q = unicode.lowercase(heiko.text.trim(query or ""))
	local head, rest = nil, {}
	for _, piece in ipairs(top or {}) do
		if head == nil and piece.piece == "header" then
			head = piece
		else
			table.insert(rest, piece)
		end
	end
	head = head or ui.header("Memory")
	if button then
		head.actions = head.actions or array({})
		table.insert(head.actions, button)
	end
	local children = { head }
	for _, piece in ipairs(rest) do
		table.insert(children, piece)
	end
	if #rest > 0 then
		table.insert(children, ui.gap("small"))
	end

	local wake_rows = {}
	local wake_items = wake and wake.items or {}
	for i = #wake_items, 1, -1 do
		local item = wake_items[i]
		if item.kind == "entry" then
			if entry_matches(item.entry, q) then
				table.insert(wake_rows, entry_row(item.entry, now))
			end
		else
			if block_matches(item, q) then
				table.insert(wake_rows, block_row(item, now))
			end
		end
	end
	if #wake_rows == 0 then
		table.insert(wake_rows, ui.empty((wake.count or 0) == 0 and "No memories yet." or "No wake lines match."))
	end

	local all_rows = {}
	for _, entry in ipairs(entries or {}) do
		if entry_matches(entry, q) then
			table.insert(all_rows, entry_row(entry, now))
		end
	end
	if #all_rows == 0 then
		table.insert(all_rows, ui.empty((wake.count or 0) == 0 and "No memories yet." or "No memories match."))
	end

	local tabs = {
		{ "Wake view", { ui.stack(wake_rows) }, badge = #wake_items, count = #wake_items },
		{ "All memories", { ui.stack(all_rows) }, badge = wake.count or 0, count = wake.count or 0 },
	}
	local search = ui.search(M.SEARCH, { placeholder = "Search memories" })
	table.insert(children, ui.tabs(M.TABS, tabs, { before = { search } }))
	return ui.stack(children)
end

-- Draws a scope's Memory page: either an opened raw entry (`params.note = "42"`),
-- an opened summary block (`params.note = "0-15"`), or the two-tab list.
function M.page(scope, budget, now, params, top, button)
	params = params or {}
	if scope == nil then
		return M.list_tree({ count = 0, items = {} }, {}, now, top, "", button)
	end
	if type(params.note) == "string" and params.note ~= "" then
		local lo, hi = tree.parse_target(params.note, false)
		if lo ~= nil then
			if hi - lo == 1 then
				local entry = scope:get(lo)
				if entry ~= nil then
					return M.entry_tree(entry, now, params.project)
				end
			else
				local meta = scope:meta()
				if lo < meta.count then
					return M.block_tree(scope:block_detail(lo, hi), now, params.project)
				end
			end
		end
	end
	local wake = scope:wake(budget)
	local entries = scope:entries({ limit = 500, reverse = true })
	local query = (params.drafts or {})[M.SEARCH] or ""
	return M.list_tree(wake, entries, now, top, query, button)
end

local function note_link_of(label, id, project)
	local raw = tree.strip_hash(tostring(id or ""))
	local to
	if heiko.text.starts_with(raw, USER) then
		to = { page = "notes", params = { note = string.sub(raw, #USER + 1) } }
	elseif raw ~= "" and project ~= nil then
		to = { page = "notes", params = { note = raw, project = project } }
	end
	if to then
		return ui.link(label, to.page, { params = to.params })
	end
	return ui.text(label)
end

function M.mark(entry, project)
	local title
	local links = {}
	if entry.kind == "recalled" then
		local count = tonumber(entry.memories) or #(entry.notes or {})
		title = "Woke with " .. heiko.count.plural(count, "memory", "memories")
		for _, recalled in ipairs(entry.notes or {}) do
			local label = recalled.title or ("#" .. tostring(recalled.id))
			table.insert(links, note_link_of(label, recalled.id, project))
		end
	elseif entry.kind == "saved" then
		title = "Saved " .. heiko.count.plural(#(entry.calls or {}), "memory", "memories")
		for _, call in ipairs(entry.calls or {}) do
			local saved = call.details
			if saved and (saved.text or saved.title or saved.id) then
				local id_str = tostring(saved.id or "")
				local text = saved.text or saved.title or id_str
				local label = id_str ~= "" and ("#" .. id_str .. " · " .. text) or text
				table.insert(links, note_link_of(label, id_str, project))
			end
		end
	elseif entry.kind == "error" then
		return { text = entry.message, tone = "bad" }
	else
		return nil
	end
	return { text = title, body = #links > 0 and ui.stack(links) or nil }
end

function M.marks(log, project)
	local out = {}
	local n = 0
	for _, entry in ipairs(log or {}) do
		local piece = M.mark(entry, project)
		if piece then
			out["m" .. n] = piece
			n += 1
		end
	end
	return out
end

function M.status(count)
	if count == nil then
		return nil
	end
	if count == 0 then
		return "no memories yet"
	end
	return heiko.count.plural(count, "memory", "memories")
end

return M
