--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local LIST_KEY = "issues-list"
local COLUMN_LIST_KEY = "issues-column-list"
local chunk_rows = kit.chunk_rows

local function active_project_name(board: any, window: heiko.Window): string
	local target: any = if kit.non_empty(board.project) then board.project else window.navigation.project
	if type(target) == "string" and #target > 0 then
		for _, project in window.navigation.projects do
			if project.id == target and type(project.name) == "string" and #project.name > 0 then
				return project.name
			end
		end
		return target
	end
	return ""
end

-- The mark an issue with runs draws when the newest is not on this
-- computer: what its column says of it.
local function column_mark(column: string): string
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

local function issue_piece(item: any, show_column: boolean): heiko.Piece
	local top_right: { heiko.Piece } = {}
	if show_column and kit.non_empty(item.column_title) then
		table.insert(top_right, ui.badge(item.column_title, false))
	end
	if kit.non_empty(item.priority) then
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
		ui.button(item.title, kit.dispatch({ kind = "issues_board_open_issue", issue = item.id }), "issue-" .. item.id),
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
							kit.dispatch({ kind = "issues_board_start_run", id = item.id }),
							"issue-start-run-" .. item.id
						),
						{ variant = "secondary" }
					),
				}),
				{ justify = "end", align = "center" }
			)
		)
	elseif kit.non_empty(item.run_title) then
		local mark = if kit.non_empty(item.run_status)
			then kit.run_group(item.run_status, "board")
			else column_mark(item.column)
		table.insert(
			card_items,
			ui.style(ui.text(item.run_title), {
				text = "caption",
				mark = mark,
			})
		)
	elseif item.runs > 0 then
		local run_label = if item.runs == 1 then "1 run" else string.format("%d runs", item.runs)
		table.insert(
			card_items,
			ui.style(ui.text(run_label), {
				text = "caption",
				mark = column_mark(item.column),
			})
		)
	elseif kit.non_empty(item.blocked_by) then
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

local function issue_list_row(item: any, compact: boolean): heiko.Piece
	local id_text = kit.mono(item.id)
	local open = ui.style(
		ui.button(item.title, kit.dispatch({ kind = "issues_board_open_issue", issue = item.id }), "issue-" .. item.id),
		{ accessible_name = item.title, variant = "ghost", grow = true }
	)
	if compact then
		local left = ui.style(ui.row({ id_text, open }), { spacing = "normal", align = "center", grow = true })
		local right: { heiko.Piece } = {}
		if kit.non_empty(item.priority) then
			table.insert(right, ui.badge(item.priority, false))
		end
		if #right > 0 then
			return kit.action_row({ left, ui.style(ui.row(right), { spacing = "small", align = "center" }) })
		end
		return kit.action_row({ left })
	end

	local run_cell: heiko.Piece? = nil
	if item.can_start_run then
		run_cell = ui.style(
			ui.button(
				"Start a run",
				kit.dispatch({ kind = "issues_board_start_run", id = item.id }),
				"issue-start-run-" .. item.id
			),
			{ variant = "secondary" }
		)
	elseif kit.non_empty(item.run_title) then
		local mark = if kit.non_empty(item.run_status)
			then kit.run_group(item.run_status, "board")
			else column_mark(item.column)
		run_cell = ui.style(ui.text(item.run_title), { text = "caption", mark = mark })
	elseif kit.non_empty(item.blocked_by) then
		run_cell = ui.style(
			ui.row({
				ui.style(ui.text("Waits on"), { text = "caption" }),
				ui.style(ui.text(item.blocked_by), { text = "mono" }),
			}),
			{ spacing = "small", align = "center" }
		)
	end

	local id_col = ui.style(ui.row({ id_text }), { max_width = 96, align = "center" })
	local title_col = ui.style(ui.row({ open }), { grow = true, align = "center" })
	local runs_col = ui.style(ui.row(if run_cell ~= nil then { run_cell } else {}), { max_width = 200, align = "center" })
	local priority_col = ui.style(
		ui.row(if kit.non_empty(item.priority) then { ui.badge(item.priority, false) } else {}),
		{ max_width = 64, justify = "end", align = "center" }
	)

	return ui.style(
		ui.row({ id_col, title_col, runs_col, priority_col }),
		{ surface = "inset", spacing = "normal", align = "center" }
	)
end

local function grouped_issue_list(board: any, compact: boolean): heiko.Piece
	local sections: { heiko.Piece } = {}
	if not compact then
		local issue_head = ui.style(ui.row({ kit.caption("Issue") }), { max_width = 96, align = "center" })
		local title_head = ui.style(ui.row({ kit.caption("Title") }), { grow = true, align = "center" })
		local runs_head = ui.style(ui.row({ kit.caption("Runs") }), { max_width = 200, align = "center" })
		local priority_head = ui.style(
			ui.row({ kit.caption("Priority") }),
			{ max_width = 64, justify = "end", align = "center" }
		)
		table.insert(
			sections,
			ui.style(
				ui.row({ issue_head, title_head, runs_head, priority_head }),
				{ surface = "table_head", align = "center", spacing = "normal" }
			)
		)
	end

	local by_column: { [string]: { any } } = {}
	for _, col in board.columns do
		by_column[col.id] = {}
	end
	for _, item in board.issues do
		local bucket = by_column[item.column]
		if bucket then
			table.insert(bucket, item)
		end
	end

	for _, col in board.columns do
		local items = by_column[col.id] or {}
		if #items > 0 then
			local group_header = ui.style(
				ui.row({
					ui.style(ui.text(col.title), { text = "body" }),
					ui.style(ui.text(tostring(#items)), { text = "mono" }),
				}),
				{ spacing = "small", align = "center" }
			)
			local row_pieces: { heiko.Piece } = {}
			for _, item in items do
				table.insert(row_pieces, issue_list_row(item, compact))
			end
			table.insert(
				sections,
				ui.style(
					ui.stack({
						group_header,
						ui.style(ui.stack(row_pieces), { spacing = "none" }),
					}),
					{ spacing = "small" }
				)
			)
		end
	end

	return ui.style(ui.stack(sections), { spacing = "normal" })
end

local function virtual_issues(
	key: string,
	revision: string,
	items: any,
	count: number,
	show_column: boolean,
	list_style: boolean,
	compact: boolean,
	window: heiko.Window
): heiko.Piece
	return kit.virtual_list({
		key = key,
		count = count,
		revision = revision,
		row_height = if list_style then 44 else 148,
		start = 0,
		rows = items,
		viewport = window.virtual_lists[key],
		render_row = function(item: any)
			local content = if list_style
				then issue_list_row(item, compact)
				else issue_piece(item, show_column)
			return { id = item.id, content = content }
		end,
	})
end

local function render(
	legacy_board: any,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state: any = (window :: any).state
	local board: any = if state ~= nil and state.issues_board ~= nil then state.issues_board else legacy_board
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0))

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
			ui.button("Board", kit.dispatch({ kind = "issues_board_mode", mode = "board" }), "issues-view-board"),
			{ selected = board.mode == "board" and not any_contrib_selected, variant = "tab" }
		),
		ui.style(
			ui.button("List", kit.dispatch({ kind = "issues_board_mode", mode = "list" }), "issues-view-list"),
			{ selected = board.mode == "list", variant = "tab" }
		),
	}
	for _, view in board.views do
		table.insert(
			view_buttons,
			ui.style(
				ui.button(
					view.label,
					kit.dispatch({ kind = "issues_board_open_view", view = view.id }),
					"issues-view-contrib-" .. view.id
				),
				{ selected = view.selected, variant = "tab" }
			)
		)
	end

	local filter_buttons: { heiko.Piece } = {}
	for _, filter in board.filters do
		table.insert(
			filter_buttons,
			ui.style(
				ui.button(
					filter.label,
					kit.dispatch({ kind = "issues_board_filter", filter = filter.id }),
					"issues-filter-" .. filter.id
				),
				{ selected = filter.active, variant = "pill" }
			)
		)
	end

	local new_issue_btn: heiko.Piece? = if board.can_create_issue
		then ui.style(
			ui.button("New issue", kit.dispatch({ kind = "issues_board_new_issue" }), "issues-new-issue"),
			{ variant = "secondary", icon = "plus" }
		)
		else nil

	local header_items: { heiko.Piece } = {}
	local buttons_per_row = math.clamp(math.floor(available / 100), 2, 8)

	if not compact and available >= 640 then
		local breadcrumb_items: { heiko.Piece } = {}
		if project_name ~= "" then
			table.insert(breadcrumb_items, ui.style(ui.text(project_name), { text = "caption" }))
			table.insert(breadcrumb_items, ui.style(ui.text("/"), { text = "caption" }))
		end
		table.insert(breadcrumb_items, ui.style(ui.text("Issues"), { text = "body" }))
		local breadcrumb_row = ui.style(ui.row(breadcrumb_items), { spacing = "small", align = "center" })
		local tabs_row = ui.style(ui.row(view_buttons), { spacing = "small", align = "center" })
		local left_row = ui.style(ui.row({ breadcrumb_row, tabs_row }), { spacing = "normal", align = "center" })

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
	elseif compact then
		local top_left = ui.style(ui.row(view_buttons), { spacing = "none", align = "center" })
		if new_issue_btn ~= nil then
			table.insert(
				header_items,
				ui.style(ui.row({ top_left, new_issue_btn }), { spacing = "small", justify = "between", align = "center" })
			)
		else
			table.insert(header_items, top_left)
		end
		if #filter_buttons > 0 then
			table.insert(header_items, ui.style(ui.row(filter_buttons), { spacing = "small", align = "center" }))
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
			table.insert(
				col_buttons,
				ui.style(
					ui.button(
						col.title,
						kit.dispatch({ kind = "issues_board_column", column = col.id }),
						"issues-column-" .. col.id
					),
					{ selected = col.selected, variant = "tab", badge = tostring(col.count) }
				)
			)
		end
		-- As many column tabs on a line as the width holds: one row of
		-- them all runs past a phone's edge.
		local cols_per_line = math.clamp(math.floor(available / 130), 2, 6)
		for _, line in chunk_rows(col_buttons, cols_per_line, "none") do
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
		if #board.columns > 0 and #board.issues <= 64 then
			return ui.with_header(header, grouped_issue_list(board, compact))
		end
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
				window
			)
		)
	end

	if compact then
		local active_column = if kit.non_empty(board.selected_column) then board.selected_column else board.columns[1].id
		local col_items: { any } = {}
		for _, item in board.issues do
			if item.column == active_column then
				table.insert(col_items, item)
			end
		end
		if #col_items == 0 then
			return ui.with_header(header, ui.style(ui.stack({}), { surface = "drop_zone" }))
		end
		if #col_items <= 64 then
			local cards: { heiko.Piece } = {}
			for _, item in col_items do
				table.insert(cards, issue_piece(item, false))
			end
			return ui.with_header(header, ui.style(ui.stack(cards), { spacing = "small" }))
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
				window
			)
		)
	end

	local by_column: { [string]: { any } } = {}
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
				ui.style(ui.text(col.title), { text = "body" }),
				ui.style(ui.text(tostring(col.count)), { text = "mono" }),
			}),
			{ spacing = "small", align = "center" }
		)
		local children_in_col: { heiko.Piece } = { col_header }
		local items = by_column[col.id] or {}
		if #items == 0 then
			table.insert(children_in_col, ui.style(ui.stack({}), { surface = "drop_zone" }))
		else
			for _, item in items do
				table.insert(children_in_col, issue_piece(item, false))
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
