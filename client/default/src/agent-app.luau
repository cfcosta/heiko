--!strict
-- An app describes the page. Only this renderer can make client actions.
local heiko = require("@heiko")
local ui = heiko.ui
local team = require("./agent-team")
local kit = require("./ui-kit")

type Piece = { piece: "stack" | "row" | "card", children: { Piece } }
	| { piece: "heading", text: string }
	| { piece: "text", text: string }
	| { piece: "mono", text: string }
	| { piece: "badge", text: string, hot: boolean }
	| { piece: "table", head: { string }, rows: { { Piece } } }
	| { piece: "input", id: string }
	| { piece: "csv", label: string }
	| { piece: "button", label: string, kind: "primary" | "plain" | "ghost" }

type View = {
	title: string,
	agent: string,
	pages: { string },
	selected: number,
	token: string,
	body: Piece,
	can_restore: boolean,
	draft_limit: number?,
	draft: { count: number, review: { index: number, page: string, labels: { string } }? }?,
} & ({ confirm: true, pending: nil, error: nil }
	| { confirm: nil, pending: true, error: nil }
	| { confirm: nil, pending: nil, error: string? })

type Request = { op: "select", page: number }
	| { op: "press", button: number }
	| { op: "export", download: number }
	| { op: "review_draft" | "close_draft" | "discard_draft" | "ask_to_restore" | "restore" | "cancel" }

local function action(view: View, request: Request): heiko.Action
	return { kind = "agent_app", token = view.token, action = request }
end

-- A leading action and subtitle describe one record. Keep the pair
-- together even when a table collapses into a list.
local function subject(cell: Piece): boolean
	if cell.piece ~= "stack" or #cell.children ~= 2 then return false end
	local first, second = cell.children[1], cell.children[2]
	return first.piece == "button" and first.kind == "ghost" and second.piece == "text"
end

-- Short controls can share a line even when form fields must stack.
-- Leave room for the input and reserve touch padding on each button.
local function fits_line(items: { Piece }, width: number): boolean
	for i, item in items do
		if i == 1 and item.piece == "input" then
			width -= 160
		elseif item.piece == "button" or item.piece == "csv" then
			local padding = if item.piece == "button" and item.kind == "ghost" then 22 else 36
			width -= padding + #item.label * 8
		else
			return false
		end
	end
	return width >= 0
end

local function render(
	view: View,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: { [string]: heiko.Piece }
): heiko.Piece
	local phone = window.state.phone_navigation ~= nil
	local width = window.viewport.width - team.width(window) - (if phone then 40 else 300)
	local compact = width < 520
	local draft = view.draft
	if draft and draft.review then
		local review = draft.review
		local fields = {
			kit.body("Copy anything you want to keep. This text stays in this window."),
		}
		if draft.count > 1 then
			table.insert(fields, kit.between({
				kit.caption(`Draft {review.index} of {draft.count}`),
				kit.button("Next draft", action(view, { op = "review_draft" }), "app-draft-next", "secondary"),
			}, "small", "center"))
		end
		for index, label in review.labels do
			table.insert(fields, kit.caption(label))
			table.insert(fields, assert(children["native/previous-field-" .. index]))
		end
		table.insert(fields, kit.button("Discard old draft", action(view, { op = "discard_draft" }), "app-draft-discard", "ghost"))
		return ui.with_header(kit.between({
			kit.heading("Unsent text · " .. review.page),
			kit.button("Close", action(view, { op = "close_draft" }), "app-draft-close", "secondary"),
		}, "small"), kit.stack(fields, "small"))
	end
	local locked = view.pending == true or view.confirm == true
	local ordinal, downloads = 0, 0
	local function draw(node: Piece, link: boolean?): heiko.Piece
		if node.piece == "heading" then
			return kit.heading(node.text)
		elseif node.piece == "text" then
			return kit.body(node.text)
		elseif node.piece == "mono" then
			return kit.mono(node.text)
		elseif node.piece == "badge" then
			return ui.badge(node.text, node.hot)
		elseif node.piece == "table" then
			local cards: { heiko.Piece } = {}
			local rows: { { string | heiko.Piece } } = {}
			local narrow = compact or width < 110 * #node.head
			for _, cells in node.rows do
				local row: { string | heiko.Piece } = {}
				local fields: { heiko.Piece } = {}
				local record = subject(cells[1])
				local details: { heiko.Piece } = {}
				local columns = math.max(1, math.floor((width - 24) / 104))
				local function flush()
					if #details == 0 then return end
					table.insert(fields, kit.row(details, "small", "start"))
					details = {}
				end
				-- Draw every cell exactly once, in the server's action order.
				for column, cell in cells do
					local piece: heiko.Piece
					if column == 1 and record and cell.piece == "stack" then
						local subtitle = cell.children[2]
						local lines: { heiko.Piece } = { kit.row({ draw(cell.children[1], true) }, "none") }
						if subtitle.piece == "text" and subtitle.text ~= "" then
							table.insert(lines, kit.caption(subtitle.text))
						end
						piece = ui.style(ui.stack(lines), { spacing = "none", grow = not narrow })
					else
						piece = draw(cell)
					end
					if not narrow then
						table.insert(row, piece)
					elseif record and column == 1 then
						table.insert(fields, piece)
					elseif record and (cell.piece == "text" or cell.piece == "badge")
						and #cell.text <= 12 and #node.head[column] <= 14 then
						table.insert(details, ui.style(ui.stack({
							kit.caption(node.head[column]), kit.row({ piece }, "none"),
						}), { grow = true, spacing = "small" }))
						if #details == columns then flush() end
					else
						flush()
						table.insert(fields, kit.between({ kit.caption(node.head[column]), piece }, "small", "center"))
					end
				end
				if narrow then
					flush()
					table.insert(cards, kit.card(fields, "normal"))
				else
					table.insert(rows, row)
				end
			end
			return if narrow then kit.stack(cards, "small") else kit.table(node.head, rows, { row_spacing = "normal" })
		elseif node.piece == "input" then
			return assert(children["native/app-field-" .. node.id])
		elseif node.piece == "csv" then
			downloads += 1
			local save = action(view, { op = "export", download = downloads })
			return ui.style(ui.button(node.label, save, "app-export-" .. downloads), {
				variant = "secondary",
				disabled = locked,
			})
		elseif node.piece == "button" then
			ordinal += 1
			local press = action(view, { op = "press", button = ordinal })
			local variant: "secondary" | "ghost" | "primary" = if node.kind == "plain" then "secondary" else node.kind
			local style: heiko.Style = { variant = variant, disabled = locked }
			if link then
				style.grow = true
				style.tone = "info"
			end
			return ui.style(ui.button(node.label, press, "app-button-" .. ordinal), style)
		end
		local pieces: { heiko.Piece } = {}
		local horizontal = node.piece == "row" and (not compact or fits_line(node.children, width))
		for _, child in node.children do
			local item = draw(child)
			if horizontal and (child.piece == "stack" or child.piece == "card" or child.piece == "input") then
				-- Neither native slots nor already styled pieces accept a second style.
				item = ui.style(ui.stack({ item }), { grow = true })
			end
			table.insert(pieces, item)
		end
		if node.piece == "card" then
			return kit.card(pieces, "small")
		elseif node.piece == "row" then
			local first, last = node.children[1], node.children[#node.children]
			if first and first.piece == "heading" and last.piece == "row"
				and (#pieces == 2 or (#pieces == 3 and node.children[2].piece == "badge")) then
				local actions = assert(table.remove(pieces))
				local title = kit.row(pieces, "normal", "center")
				return if compact then kit.stack({ title, actions }, "small")
					else kit.between({ title, actions }, "normal", "center")
			end
			if horizontal then
				return kit.row(pieces, if compact then "small" else "normal", if first and first.piece == "stack" then "start" else "center")
			end
			return kit.stack(pieces, "small")
		end
		return kit.stack(pieces, "normal")
	end

    local heading: { heiko.Piece } = {}
    if phone then
        local err = kit.error_banner(view.error)
        if err then table.insert(heading, err) end
        if view.pending then table.insert(heading, kit.caption("Saving…", "info")) end
    else
        table.insert(heading,kit.page_header({
            title = view.title,
            title_text = "title",
            breadcrumbs = { kit.caption(view.agent, "neutral") },
            badges = if view.pending then { ui.badge("Saving…", false) } else nil,
            error = view.error,
        }))
    end
	if #view.pages > 1 then
		local tabs: { heiko.Piece } = {}
		for index, label in view.pages do
			local select = action(view, { op = "select", page = index })
			table.insert(tabs, ui.style(ui.button(label, select, "app-page-" .. index), {
				variant = "tab",
				selected = view.selected == index,
				disabled = locked,
			}))
		end
		for _, row in kit.chunk_rows(tabs, if compact then 3 else 6, "small") do
			table.insert(heading, row)
		end
	end

	local contents = { draw(view.body) }
	if view.draft_limit then
		table.insert(contents, 1, kit.body(`This app has {view.draft_limit} unsent forms. Save or discard one before editing here. An app update could lose new edits to this form.`))
	end
	if draft then
		table.insert(contents, 1, kit.button("Review unsent text", action(view, { op = "review_draft" }), "app-draft-review", "secondary"))
	end
	if view.confirm then
		table.insert(heading, kit.confirm_row({
			prompt = "Restore the previous version of " .. view.title .. "? Your current records will stay.",
			confirm_label = "Restore",
			on_confirm = action(view, { op = "restore" }),
			confirm_key = "app-restore",
			on_cancel = action(view, { op = "cancel" }),
			cancel_key = "app-cancel",
		}))
	elseif view.can_restore and not view.pending then
		table.insert(contents, kit.button("Restore previous version", action(view, { op = "ask_to_restore" }), "app-ask-restore", "ghost"))
	end
	local body=kit.stack(contents, "large")
    return if #heading == 0 then body else ui.with_header(kit.stack(heading, "normal"), body)
end

return table.freeze({ render = render })
