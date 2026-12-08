-- The notes, as their pages show them (heiko-memory's `ui::page`): a
-- search beside kind tabs, and the notes in ruled rows. A note
-- opens in place of the list, with a small map of its links and the links
-- themselves under it. What a run recalled and saved, in its transcript.
--
-- A notebook is a scope's current notes, newest first, each as the page
-- shows it: `{ id, title, kind, body, links, paths, written_by, edited }`,
-- `body` its paragraphs (a stale mark, the description, then the body's),
-- `links` `{ to, why }` each, `paths` the files it is about. A project's
-- notebook is the notes of all its repositories: a note of any but the
-- first is named `@<repository>:<id>`, and says which repository it is
-- in, `repository`.
local heiko = require("heiko")
local note = require("note")
local ui = heiko.ui

local M = {}

-- What an id of the person's notes starts with.
local USER = "user:"

-- How long before `now` the time `then` was, both in milliseconds, in
-- the largest whole unit: `just now`, `5 minutes ago`, `2 days ago`.
function M.ago(now, then_)
	local seconds = math.floor(math.max(0, now - then_) / 1000)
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

-- Who wrote a note, in words.
local IMPORTED_BY = {
	claude_code = "from Claude Code",
	codex = "from Codex",
	antigravity = "from Antigravity",
}

local function by_of(source)
	local imported = source.imported
	if imported then
		return IMPORTED_BY[imported.from] or "from Claude Code"
	end
	if source.by == "user" then
		return "from the user"
	elseif source.by == "agent" then
		return "by the agent"
	end
	return "inferred"
end

-- One note as the page shows it, edited as long before `now` as it was.
function M.entry(n, now)
	local body = {}
	if n.stale ~= nil then
		table.insert(body, "May be stale: " .. n.stale .. ".")
	end
	if n.description ~= "" then
		table.insert(body, n.description)
	end
	local rest = n.body
	local at = 1
	while true do
		local from, to = string.find(rest, "\n\n", at, true)
		local paragraph = string.sub(rest, at, (from or #rest + 1) - 1)
		paragraph = string.gsub(heiko.text.trim(paragraph), "\n", " ")
		if paragraph ~= "" then
			table.insert(body, paragraph)
		end
		if from == nil then
			break
		end
		at = to + 1
	end
	-- What was tried for the problem, oldest first.
	local said = { worked = "Worked", failed = "Failed", untested = "Untested" }
	local attempt_lines = {}
	for _, attempt in ipairs(n.attempts or {}) do
		local line = said[attempt.outcome] .. ": " .. attempt.what
		if attempt.evidence ~= nil then
			line ..= " (" .. attempt.evidence .. ")"
		end
		table.insert(body, line)
		local md_line = "- **" .. said[attempt.outcome] .. ":** " .. attempt.what
		if attempt.evidence ~= nil then
			md_line ..= " (`" .. attempt.evidence .. "`)"
		end
		table.insert(attempt_lines, md_line)
	end
	local detail_parts = {}
	local trimmed_body = heiko.text.trim(n.body)
	if trimmed_body ~= "" then
		table.insert(detail_parts, trimmed_body)
	end
	if #attempt_lines > 0 then
		table.insert(detail_parts, table.concat(attempt_lines, "\n"))
	end
	local seen, paths = {}, {}
	local function path(p)
		if not seen[p] then
			seen[p] = true
			table.insert(paths, p)
		end
	end
	for _, link in ipairs(n.links or {}) do
		if link.type == "about" then
			path(link.to)
		end
	end
	for _, file in ipairs(n.source.files or {}) do
		path(file)
	end
	table.sort(paths)
	local links = {}
	for _, link in ipairs(note.all_links(n)) do
		if link.type ~= "about" then
			table.insert(links, { to = link.to, why = link.why or (string.gsub(link.type, "_", " ")) })
		end
	end
	local by = by_of(n.source)
	return {
		id = n.id,
		title = n.title,
		kind = n.type,
		stale = n.stale,
		description = n.description ~= "" and n.description or nil,
		detail_body = table.concat(detail_parts, "\n\n"),
		body = body,
		links = links,
		paths = paths,
		by = by,
		model = n.source.model,
		written_by = n.type .. " " .. by .. (n.source.model and (", on " .. n.source.model) or ""),
		edited = M.ago(now, n.updated),
	}
end

-- The current notes of `repositories` (`{ name, prefix, scope }` each, as
-- `memory.scopes` gives a project's), newest first, as the project's
-- page lists them. Superseded notes stay in their history, off the list.
-- A note's id, and its links', start with its repository's `prefix`:
-- links stay within a repository.
function M.project_book(repositories, now)
	local current = {}
	for at, repository in ipairs(repositories) do
		for _, n in ipairs(repository.scope.notes:list()) do
			if not note.is_superseded(n) then
				table.insert(current, { note = n, of = repository, at = at })
			end
		end
	end
	table.sort(current, function(a, b)
		if a.note.updated ~= b.note.updated then
			return a.note.updated > b.note.updated
		elseif a.note.id ~= b.note.id then
			return a.note.id < b.note.id
		end
		return a.at < b.at
	end)
	local book = {}
	for _, each in ipairs(current) do
		local entry = M.entry(each.note, now)
		entry.id = each.of.prefix .. entry.id
		for _, link in ipairs(entry.links) do
			link.to = each.of.prefix .. link.to
		end
		if each.at > 1 then
			entry.repository = each.of.name
		end
		table.insert(book, entry)
	end
	return book
end

-- The current notes in `notes` (a scope's store), newest first, as their
-- page lists them.
function M.notebook(notes, now)
	return M.project_book({ { prefix = "", scope = { notes = notes } } }, now)
end

local function find(book, id)
	for _, n in ipairs(book) do
		if n.id == id then
			return n
		end
	end
	return nil
end

-- Notes that link to `id`, with why.
local function backlinks(book, id)
	local out = {}
	for _, n in ipairs(book) do
		for _, link in ipairs(n.links) do
			if link.to == id then
				table.insert(out, { note = n, why = link.why })
				break
			end
		end
	end
	return out
end

-- The first sentence, trimmed to a scannable length, for lists.
local function snippet(n)
	local first = n.description or n.body[1] or ""
	local stop = string.find(first, ". ", 1, true)
	local short = stop and string.sub(first, 1, stop) or first
	if #short > 160 then
		local cut = string.sub(short, 1, 159)
		local space = string.match(cut, "^(.*)%s+%S*$")
		short = (space and #space >= 80 and space or cut) .. "…"
	end
	return short
end

local PLURALS = {
	fact = "Facts",
	convention = "Conventions",
	decision = "Decisions",
	gotcha = "Gotchas",
	procedure = "Procedures",
	case = "Cases",
	preference = "Preferences",
	index = "Indexes",
}

-- Whether `n` matches `query`, already lowercase.
local function matches(n, query)
	if query == "" or string.find(string.lower(n.title), query, 1, true) then
		return true
	end
	for _, paragraph in ipairs(n.body) do
		if string.find(string.lower(paragraph), query, 1, true) then
			return true
		end
	end
	return false
end

-- How linked a note is; nothing for a note no other links.
local function links_of(n)
	if n == 0 then
		return nil
	end
	return heiko.count.plural(n, "link")
end

-- A note in the list, as a row that opens it: its title, its kind, how
-- linked it is and when it was edited (after the repository it is in,
-- for a note outside the project's first); under them, the start of its
-- text.
local function row(book, n)
	local linked = #n.links + #backlinks(book, n.id)
	return ui.note({
		title = n.title,
		pill = n.kind,
		links = links_of(linked),
		age = n.repository and (n.repository .. " · " .. n.edited) or n.edited,
		text = (string.gsub(snippet(n), "`", "")),
		page = "notes",
		params = { note = n.id },
	})
end

-- The tabs of the list's kinds.
M.KINDS = "kinds"

-- The list: its head, `top`'s if it brings one (what the person's notes
-- are) or Memory's, with `button`, the way to import; the rest of `top`
-- (a banner); then the search beside a tab for every note and one for
-- each kind there is, each with its count and a ruled row for each of
-- its notes that matches `query`.
function M.list_tree(book, top, query, button)
	query = string.lower(query or "")
	local head, rest = nil, {}
	for _, piece in ipairs(top) do
		if head == nil and piece.piece == "header" then
			head = piece
		else
			table.insert(rest, piece)
		end
	end
	head = head or ui.header("Memory")
	if button then
		table.insert(head.actions, button)
	end
	local children = { head }
	for _, piece in ipairs(rest) do
		table.insert(children, piece)
	end
	if #rest > 0 then
		table.insert(children, ui.gap("small"))
	end
	local function tab(name, kind)
		local count, rows = 0, {}
		for _, n in ipairs(book) do
			if kind == nil or n.kind == kind then
				count += 1
				if matches(n, query) then
					table.insert(rows, row(book, n))
				end
			end
		end
		if #rows == 0 then
			table.insert(rows, ui.empty(#book == 0 and "No notes yet." or "No notes match."))
		end
		return { name, { ui.stack(rows) }, badge = count, count = count }
	end
	local tabs = { tab("All", nil) }
	for _, each in ipairs(note.TYPES) do
		local kind = tab(PLURALS[each], each)
		if kind.count > 0 then
			table.insert(tabs, kind)
		end
	end
	local search = ui.search(M.SEARCH, { placeholder = "Search notes" })
	table.insert(children, ui.tabs(M.KINDS, tabs, { before = { search } }))
	return ui.stack(children)
end

-- What the person's notes are, over their list: the page's head.
function M.yours()
	return ui.header("Your notes")
end

-- A row for each of `links`: the note, opening it, with its kind and why.
local function link_rows(links)
	local out = {}
	for _, link in ipairs(links) do
		local trailing = {}
		if link.note.kind and link.note.kind ~= "" then
			table.insert(trailing, ui.pill(link.note.kind))
		end
		if link.why and link.why ~= "" then
			table.insert(trailing, ui.toned(link.why, "neutral"))
		end
		table.insert(
			out,
			ui.change(link.note.title, {
				trailing = trailing,
				page = "notes",
				params = { note = link.note.id },
			})
		)
	end
	return out
end

-- Fixed spots, staggered so labels never share a line: links out above
-- the note, backlinks below it.
local ABOVE = { { 0.22, 0.2 }, { 0.78, 0.26 }, { 0.5, 0.06 } }
local BELOW = { { 0.22, 0.7 }, { 0.5, 0.82 }, { 0.78, 0.66 } }

-- The note's links out and in, as a small map and as lists. When the note
-- has no neighbors yet, omit the empty graph canvas and zero-count footers.
local function neighborhood(book, n)
	local out = {}
	for _, link in ipairs(n.links) do
		local to = find(book, link.to)
		if to then
			table.insert(out, { note = to, why = link.why })
		end
	end
	local back = backlinks(book, n.id)
	if #out == 0 and #back == 0 then
		return { ui.gap("small"), ui.toned("No linked notes yet.", "neutral") }
	end
	local nodes = { { id = "note", x = 0.5, y = 0.5, tone = "neutral", focus = true } }
	local edges = {}
	local spots = {}
	for i, link in ipairs(out) do
		if ABOVE[i] then
			table.insert(spots, { "out", link.note, ABOVE[i], "info" })
		end
	end
	for i, link in ipairs(back) do
		if BELOW[i] then
			table.insert(spots, { "back", link.note, BELOW[i], "neutral" })
		end
	end
	for i, spot in ipairs(spots) do
		local id = spot[1] .. "-" .. (i - 1)
		table.insert(edges, { "note", id })
		table.insert(nodes, {
			id = id,
			label = spot[2].title,
			x = spot[3][1],
			y = spot[3][2],
			tone = spot[4],
			page = "notes",
			params = { note = spot[2].id },
		})
	end
	local lists = {
		ui.gap("small"),
		ui.heading("Neighborhood"),
		ui.card({ ui.graph(nodes, edges, 11) }),
	}
	if #out > 0 then
		table.insert(lists, ui.gap("small"))
		table.insert(lists, ui.heading("Links out · " .. #out))
		table.insert(lists, ui.card(link_rows(out)))
	end
	if #back > 0 then
		table.insert(lists, ui.gap("small"))
		table.insert(lists, ui.heading("Backlinks · " .. #back))
		table.insert(lists, ui.card(link_rows(back)))
	end
	return lists
end

-- A note: a clean top bar with back navigation and quiet metadata, the
-- title, lead summary, Markdown body and referenced paths framed in a
-- reading card, and its linked neighborhood below when non-empty.
function M.note_tree(book, n, project)
	local back_args = project and { page = "notes", project = project } or { page = "notes" }
	local top_bar = {
		ui.button("All notes", "heiko.open", back_args, "plain", "back", "small"),
		ui.spacer(),
		ui.pill(n.kind),
	}
	if n.repository then
		table.insert(top_bar, ui.pill(n.repository, true))
	end
	if n.by then
		table.insert(top_bar, ui.toned(n.by, "neutral"))
	elseif n.written_by then
		table.insert(top_bar, ui.toned(n.written_by, "neutral"))
	end
	if n.model then
		table.insert(top_bar, ui.num(n.model))
	end
	table.insert(top_bar, ui.num("edited " .. n.edited))

	local article = {}
	if n.stale ~= nil then
		table.insert(article, ui.toned("May be stale: " .. n.stale .. ".", "warn"))
	end
	local body_md = n.detail_body
	if body_md == nil then
		body_md = table.concat(n.body or {}, "\n\n")
	end
	table.insert(article, ui.title(n.title, n.description))
	if body_md ~= "" then
		table.insert(article, ui.rule())
		table.insert(article, ui.markdown(body_md))
	end
	table.insert(article, ui.rule())
	local foot = {}
	for _, p in ipairs(n.paths or {}) do
		table.insert(foot, ui.pill(p, true))
	end
	if #foot > 0 then
		table.insert(foot, ui.spacer())
	end
	table.insert(foot, ui.toned(n.id, "neutral", true))
	table.insert(article, ui.row(foot))

	local children = {
		ui.row(top_bar),
		ui.card(article),
	}
	for _, piece in ipairs(neighborhood(book, n)) do
		table.insert(children, piece)
	end
	return ui.stack(children)
end

-- The page of `book`: the note `params.note` open, or the list.
function M.page(book, params, top, button)
	local open = params.note and find(book, params.note)
	if open then
		return M.note_tree(book, open, params.project)
	end
	local query = (params.drafts or {})[M.SEARCH] or ""
	return M.list_tree(book, top, query, button)
end

-- The notes page's search input.
M.SEARCH = "search"

-- A note's title as a link to its page: the page of the notes of the
-- project with the id `project`, where the note is called
-- `page_id(id)`; or for an id of the person's (`user:<id>`), of theirs,
-- as the page with no project is. Without an id, or a project for one
-- of its notes, it is its title alone.
local function note_link_of(title, id, project, page_id)
	local to
	if id ~= nil and string.sub(id, 1, #USER) == USER then
		to = { page = "notes", params = { note = string.sub(id, #USER + 1) } }
	elseif id ~= nil and project ~= nil then
		to = { page = "notes", params = { note = page_id(id), project = project } }
	end
	if to then
		return ui.link(title, to.page, { params = to.params })
	end
	return ui.text(title)
end

-- One of memory's marks in a transcript, of a log entry of a run in the
-- project with the id `project`, as a line of words (ADR 0073): the
-- notes it started with or saved, each a link that opens its note
-- once the line is opened; what failed. Nil for what shows none (a
-- stale mark). `page_id` gives the name the project's page has for a
-- note the run calls `id`.
function M.mark(entry, project, page_id)
	local title
	local links = {}
	if entry.kind == "recalled" then
		title = "Recalled " .. heiko.count.plural(#entry.notes, "note")
		for _, recalled in ipairs(entry.notes) do
			table.insert(links, note_link_of(recalled.title, recalled.id, project, page_id))
		end
	elseif entry.kind == "saved" then
		title = "Saved " .. heiko.count.plural(#entry.calls, "note")
		for _, call in ipairs(entry.calls) do
			local saved = call.details
			if saved and (saved.title or saved.id) then
				table.insert(links, note_link_of(saved.title or saved.id, saved.id, project, page_id))
			end
		end
	elseif entry.kind == "error" then
		return { text = entry.message, tone = "bad" }
	else
		return nil
	end
	return { text = title, body = #links > 0 and ui.stack(links) or nil }
end

-- The marks of a run's `log`, by key: `m0`, `m1`, … for those that show.
function M.marks(log, project, page_id)
	local out = {}
	local n = 0
	for _, entry in ipairs(log or {}) do
		local piece = M.mark(entry, project, page_id)
		if piece then
			out["m" .. n] = piece
			n += 1
		end
	end
	return out
end

-- The plugin's line in the run's plugin list, of how many notes the
-- project had as the run started.
function M.status(notes)
	if notes == nil then
		return nil
	end
	if notes == 0 then
		return "no notes yet"
	end
	return heiko.count.plural(notes, "note")
end

return M
