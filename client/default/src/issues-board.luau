--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local LIST_KEY = "issues-list"
local COLUMN_LIST_KEY = "issues-column-list"
local chunk_rows = kit.chunk_rows

local function active_project_name(board: heiko.IssuesBoard, window: heiko.Window): string
	local target = if board.project ~= "" then board.project else window.navigation.project
	if target ~= nil and target ~= "" then
		for _, project in window.navigation.projects do
			if project.id == target and project.name ~= "" then
				return project.name
			end
		end
		return target
	end
	return ""
end

local function run_status_mark(column: string): string
	if column == "in_progress" then
		return "working"
	elseif column == "to_land" or column == "review" then
		return "ready_to_land"
	elseif column == "done" then
		return "done"
	elseif column == "blocked" then
		return "held"
	end
	return "idle"
end

local function issue_piece(item: heiko.IssuesBoardItem, show_column: boolean, nav: heiko.Navigation): heiko.Piece
	local top_right: { heiko.Piece } = {}
	if show_column and item.column_title ~= "" then
		table.insert(top_right, ui.badge(item.column_title, false))
	end
	if item.priority ~= "" then
		table.insert(top_right, ui.badge(item.priority, false))
	end

	local id_text = ui.style(ui.text(item.id), { text = "mono" })
	local top_row: heiko.Piece = if #top_right > 0
		then ui.style(
			ui.row({
				id_text,
				ui.style(ui.row(top_right), { spacing = "small", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		)
		else id_text

	local open = ui.style(
		ui.button(item.title, nav.issues_board({ kind = "open_issue", issue = item.id }), "issue-" .. item.id),
		{ accessible_name = item.title, variant = "ghost", grow = true }
	)

	local card_items: { heiko.Piece } = {
		top_row,
		ui.style(ui.row({ open }), { spacing = "none", align = "center" }),
	}

	if item.can_start_run then
		table.insert(
			card_items,
			ui.style(
				ui.row({
					ui.style(
						ui.button(
							"Start a run",
							nav.issues_board({ kind = "start_run", id = item.id }),
							"issue-start-run-" .. item.id
						),
						{ variant = "secondary" }
					),
				}),
				{ justify = "end", align = "center" }
			)
		)
	elseif item.run_title ~= nil and item.run_title ~= "" then
		local status_mark = if item.run_status ~= nil and item.run_status ~= ""
			then item.run_status
			else run_status_mark(item.column)
		table.insert(
			card_items,
			ui.style(ui.text(item.run_title), {
				text = "caption",
				mark = status_mark,
			})
		)
	elseif item.runs > 0 then
		local run_label = if item.runs == 1 then "1 run" else string.format("%d runs", item.runs)
		table.insert(
			card_items,
			ui.style(ui.text(run_label), {
				text = "caption",
				mark = run_status_mark(item.column),
			})
		)
	elseif item.blocked_by ~= nil and item.blocked_by ~= "" then
		table.insert(
			card_items,
			ui.style(
				ui.row({
					ui.style(ui.text("Waits on"), { text = "caption" }),
					ui.style(ui.text(item.blocked_by), { text = "mono" }),
				}),
				{ spacing = "small", align = "center" }
			)
		)
	end

	return ui.style(ui.stack(card_items), { surface = "card", spacing = "small" })
end

local function issue_list_row(
	item: heiko.IssuesBoardItem,
	show_column: boolean,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local id_text = kit.mono(item.id)
	local open = ui.style(
		ui.button(item.title, nav.issues_board({ kind = "open_issue", issue = item.id }), "issue-" .. item.id),
		{ accessible_name = item.title, variant = "ghost", grow = true }
	)
	local cells: { heiko.Piece } = { id_text, open }
	if not compact then
		if show_column and item.column_title ~= "" then
			table.insert(cells, kit.caption(item.column_title))
		end
		if item.priority ~= "" then
			table.insert(cells, kit.caption(item.priority))
		end
	elseif show_column and item.column_title ~= "" then
		table.insert(cells, kit.caption(item.column_title))
	end
	return kit.action_row(cells)
end

local function virtual_issues(
	key: string,
	revision: string,
	items: any,
	count: number,
	show_column: boolean,
	list_style: boolean,
	compact: boolean,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	return kit.virtual_list({
		key = key,
		count = count,
		revision = revision,
		row_height = if list_style then 44 else 104,
		start = 0,
		rows = items,
		viewport = window.virtual_lists[key],
		render_row = function(item: heiko.IssuesBoardItem)
			local content = if list_style
				then issue_list_row(item, show_column, compact, nav)
				else issue_piece(item, show_column, nav)
			return { id = item.id, content = content }
		end,
	})
end

local function render(
	board: heiko.IssuesBoard,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if window.sidebar then 244 else 0))

	local project_name = active_project_name(board, window)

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

	local filter_buttons: { heiko.Piece } = {}
	for _, filter in board.filters do
		table.insert(
			filter_buttons,
			ui.style(
				ui.button(filter.label, nav.issues_board({ kind = "filter", filter = filter.id }), "issues-filter-" .. filter.id),
				{ selected = filter.active, variant = "pill" }
			)
		)
	end

	local new_issue_btn: heiko.Piece? = if board.can_create_issue
		then ui.style(
			ui.button("New issue", nav.issues_board({ kind = "new_issue" }), "issues-new-issue"),
			{ variant = "secondary", icon = "plus" }
		)
		else nil

	local header_items: { heiko.Piece } = {}
	local buttons_per_row = math.clamp(math.floor(available / 100), 2, 8)

	if not compact and available >= 640 then
		local left_items: { heiko.Piece } = {}
		if project_name ~= "" then
			table.insert(left_items, ui.style(ui.text(project_name), { text = "caption" }))
			table.insert(left_items, ui.style(ui.text("/"), { text = "caption" }))
		end
		table.insert(left_items, ui.style(ui.text("Issues"), { text = "heading" }))
		for _, btn in view_buttons do
			table.insert(left_items, btn)
		end
		local left_row = ui.style(ui.row(left_items), { spacing = "small", align = "center" })

		local right_items: { heiko.Piece } = {}
		for _, btn in filter_buttons do
			table.insert(right_items, btn)
		end
		if new_issue_btn ~= nil then
			table.insert(right_items, new_issue_btn)
		end

		if #right_items > 0 then
			local right_row = ui.style(ui.row(right_items), { spacing = "small", align = "center" })
			table.insert(
				header_items,
				ui.style(ui.row({ left_row, right_row }), { spacing = "normal", justify = "between", align = "center" })
			)
		else
			table.insert(header_items, left_row)
		end
	else
		local title_left: { heiko.Piece } = { ui.style(ui.text("Issues"), { text = "heading" }) }
		if board.has_book then
			table.insert(title_left, ui.style(ui.text(tostring(board.filtered_count)), { text = "caption" }))
		end
		local title_left_row = ui.style(ui.row(title_left), { spacing = "small", align = "center" })
		if new_issue_btn ~= nil then
			table.insert(
				header_items,
				ui.style(ui.row({ title_left_row, new_issue_btn }), { spacing = "small", justify = "between", align = "center" })
			)
		else
			table.insert(header_items, title_left_row)
		end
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

	local header = if #header_items == 1
		then header_items[1]
		else ui.style(ui.stack(header_items), { spacing = "small" })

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
				board.issues,
				#board.issues,
				show_column,
				true,
				compact,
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
			return ui.with_header(header, ui.style(ui.stack({}), { surface = "drop_zone" }))
		end
		return ui.with_header(
			header,
			virtual_issues(
				COLUMN_LIST_KEY,
				board.revision,
				col_items,
				#col_items,
				false,
				false,
				compact,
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
				ui.style(ui.text(tostring(col.count)), { text = "caption" }),
			}),
			{ spacing = "small", align = "center" }
		)
		local children_in_col: { heiko.Piece } = { col_header }
		local items = by_column[col.id] or {}
		if #items == 0 then
			table.insert(children_in_col, ui.style(ui.stack({}), { surface = "drop_zone" }))
		else
			for _, item in items do
				table.insert(children_in_col, issue_piece(item, false, nav))
			end
		end
		table.insert(sections, ui.style(ui.stack(children_in_col), { grow = true, spacing = "small" }))
	end

	local per_row = if available >= 760
		then 5
		elseif available >= 520 then 3
		elseif available >= 360 then 2
		else 1

	if #sections <= per_row then
		return ui.with_header(header, ui.style(ui.row(sections), { spacing = "normal", align = "start" }))
	end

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
