--!strict

local heiko = require("heiko")
local ui = heiko.ui

local LIST_KEY = "issues-list"
local COLUMN_LIST_KEY = "issues-column-list"

local function chunk_rows(items: { heiko.Piece }, per_row: number, spacing: ("small" | "normal")?): { heiko.Piece }
	local rows: { heiko.Piece } = {}
	local line: { heiko.Piece } = {}
	local limit = math.max(1, per_row)
	for _, item in items do
		table.insert(line, item)
		if #line == limit then
			table.insert(rows, ui.style(ui.row(line), { spacing = spacing or "small" }))
			line = {}
		end
	end
	if #line > 0 then
		table.insert(rows, ui.style(ui.row(line), { spacing = spacing or "small" }))
	end
	return rows
end

local function issue_caption(item: heiko.IssuesBoardItem, show_column: boolean): string
	local parts: { string } = { item.id }
	if show_column and item.column_title ~= "" then
		table.insert(parts, item.column_title)
	end
	if item.priority ~= "" then
		table.insert(parts, item.priority)
	end
	if item.runs == 1 then
		table.insert(parts, "1 run")
	elseif item.runs > 1 then
		table.insert(parts, string.format("%d runs", item.runs))
	end
	return table.concat(parts, " · ")
end

local function issue_piece(item: heiko.IssuesBoardItem, show_column: boolean, nav: heiko.Navigation): heiko.Piece
	local open = ui.style(
		ui.button(item.title, nav.issues_board({ kind = "open_issue", issue = item.id }), "issue-" .. item.id),
		{ accessible_name = item.title, variant = "ghost" }
	)
	local meta = ui.style(ui.text(issue_caption(item, show_column)), { text = "caption" })
	return ui.style(ui.stack({ open, meta }), { surface = "card", spacing = "small" })
end

local function virtual_issues(
	key: string,
	revision: string,
	count: number,
	item_at: (number) -> heiko.IssuesBoardItem,
	show_column: boolean,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local source: heiko.VirtualSource = {
		key = key,
		count = count,
		revision = revision,
		row_height = 84,
		locate = function(_)
			return nil
		end,
		read_rows = function(start, length)
			local rows: { heiko.VirtualRow } = {}
			for index = start, start + length - 1 do
				local item = item_at(index + 1)
				table.insert(rows, { id = item.id, content = issue_piece(item, show_column, nav) })
			end
			return { revision = revision, rows = rows }
		end,
	}
	return ui.virtual_list(source, window.virtual_lists[key])
end

local function render(
	board: heiko.IssuesBoard,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if window.sidebar then 244 else 0))

	local title_items: { heiko.Piece } = { ui.style(ui.text("Issues"), { text = "heading" }) }
	if board.has_book then
		table.insert(title_items, ui.badge(tostring(board.filtered_count), false))
	end

	local any_contrib_selected = false
	for _, view in board.views do
		if view.selected then
			any_contrib_selected = true
			break
		end
	end

	local view_buttons: { heiko.Piece } = {
		ui.style(
			ui.button("Board", nav.issues_board({ kind = "mode", mode = "board" }), "issues-view-board"),
			{ selected = board.mode == "board" and not any_contrib_selected, variant = "tab" }
		),
		ui.style(
			ui.button("List", nav.issues_board({ kind = "mode", mode = "list" }), "issues-view-list"),
			{ selected = board.mode == "list", variant = "tab" }
		),
	}
	for _, view in board.views do
		table.insert(
			view_buttons,
			ui.style(
				ui.button(view.label, nav.issues_board({ kind = "open_view", view = view.id }), "issues-view-contrib-" .. view.id),
				{ selected = view.selected, variant = "tab" }
			)
		)
	end

	local header_items: { heiko.Piece } = {
		ui.style(ui.row(title_items), { spacing = "small", justify = "between", align = "center" }),
	}
	local buttons_per_row = math.clamp(math.floor(available / 100), 2, 8)
	local filter_buttons: { heiko.Piece } = {}
	for _, filter in board.filters do
		table.insert(
			filter_buttons,
			ui.style(
				ui.button(filter.label, nav.issues_board({ kind = "filter", filter = filter.id }), "issues-filter-" .. filter.id),
				{ selected = filter.active, variant = if filter.active then "tab" else "ghost" }
			)
		)
	end

	if not compact and available >= 640 and #view_buttons <= buttons_per_row and #filter_buttons <= buttons_per_row then
		local view_row = ui.style(ui.row(view_buttons), { spacing = "small", align = "center" })
		if #filter_buttons > 0 then
			local filter_row = ui.style(ui.row(filter_buttons), { spacing = "small", align = "center" })
			table.insert(
				header_items,
				ui.style(ui.row({ view_row, filter_row }), { spacing = "normal", justify = "between", align = "center" })
			)
		else
			table.insert(header_items, view_row)
		end
	else
		for _, line in chunk_rows(view_buttons, buttons_per_row, "small") do
			table.insert(header_items, line)
		end
		if #filter_buttons > 0 then
			for _, line in chunk_rows(filter_buttons, buttons_per_row, "small") do
				table.insert(header_items, line)
			end
		end
	end

	if compact and board.mode == "board" and #board.columns > 0 then
		local col_buttons: { heiko.Piece } = {}
		for _, col in board.columns do
			local label = string.format("%s (%d)", col.title, col.count)
			table.insert(
				col_buttons,
				ui.style(
					ui.button(label, nav.issues_board({ kind = "column", column = col.id }), "issues-column-" .. col.id),
					{ selected = col.selected, variant = "tab" }
				)
			)
		end
		local cols_per_line = math.clamp(math.floor(available / 130), 2, 6)
		for _, line in chunk_rows(col_buttons, cols_per_line, "small") do
			table.insert(header_items, line)
		end
	end

	local moves = if board.has_moves then children["native/issues-proposed-moves"] else nil
	if moves then
		table.insert(header_items, moves)
	end

	local header = ui.style(ui.stack(header_items), { spacing = "small" })

	if not board.has_book or board.total_count == 0 then
		return ui.with_header(header, ui.text("No issues in this project."))
	end

	if board.filtered_count == 0 then
		return ui.with_header(header, ui.text("No issues match the active filters."))
	end

	if board.mode == "list" or #board.columns == 0 then
		local show_column = board.mode == "list" and #board.columns > 0
		return ui.with_header(
			header,
			virtual_issues(
				LIST_KEY,
				board.revision,
				#board.issues,
				function(i)
					return board.issues[i]
				end,
				show_column,
				window,
				nav
			)
		)
	end

	if compact then
		local active_column = board.selected_column or board.columns[1].id
		local col_items: { heiko.IssuesBoardItem } = {}
		for _, item in board.issues do
			if item.column == active_column then
				table.insert(col_items, item)
			end
		end
		if #col_items == 0 then
			return ui.with_header(header, ui.style(ui.text("No issues"), { text = "caption" }))
		end
		return ui.with_header(
			header,
			virtual_issues(
				COLUMN_LIST_KEY,
				board.revision,
				#col_items,
				function(i)
					return col_items[i]
				end,
				false,
				window,
				nav
			)
		)
	end

	local by_column: { [string]: { heiko.IssuesBoardItem } } = {}
	for _, col in board.columns do
		by_column[col.id] = {}
	end
	for _, item in board.issues do
		local bucket = by_column[item.column]
		if bucket then
			table.insert(bucket, item)
		end
	end

	local sections: { heiko.Piece } = {}
	for _, col in board.columns do
		local col_header = ui.style(
			ui.row({
				ui.style(
					ui.button(col.title, nav.issues_board({ kind = "column", column = col.id }), "issues-column-" .. col.id),
					{ selected = col.selected, variant = "ghost" }
				),
				ui.badge(tostring(col.count), false),
			}),
			{ spacing = "small", justify = "between", align = "center" }
		)
		local children_in_col: { heiko.Piece } = { col_header }
		local items = by_column[col.id] or {}
		if #items == 0 then
			table.insert(children_in_col, ui.style(ui.text("No issues"), { text = "caption" }))
		else
			for _, item in items do
				table.insert(children_in_col, issue_piece(item, false, nav))
			end
		end
		table.insert(sections, ui.style(ui.stack(children_in_col), { surface = "panel", spacing = "small" }))
	end

	local per_row = if available >= 600 then math.clamp(math.floor(available / 190), 2, 5) else 1
	local bands: { heiko.Piece } = {}
	local line: { heiko.Piece } = {}
	for _, section in sections do
		table.insert(line, section)
		if #line == per_row then
			table.insert(bands, ui.style(ui.row(line), { spacing = "normal", align = "start" }))
			line = {}
		end
	end
	if #line > 0 then
		table.insert(bands, ui.style(ui.row(line), { spacing = "normal", align = "start" }))
	end

	return ui.with_header(header, ui.style(ui.stack(bands), { spacing = "normal" }))
end

return table.freeze({ render = render })
