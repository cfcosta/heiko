--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local TOKENS_COL_WIDTH = 96
local STATUS_COL_WIDTH = 96

local function row_piece(run: heiko.HistoryRow, page: heiko.History, compact: boolean): heiko.Piece
	local open = ui.style(
		ui.button(
			run.title,
			kit.dispatch({
				kind = "history_open",
				run = run.id,
				project = page.project,
				revision = page.revision,
			}),
			"open"
		),
		{
			variant = "ghost",
			selected = run.selected,
			mark = kit.run_group(run.status),
			grow = true,
		}
	)
	-- The button grows along a row of its own: straight in the stacks
	-- below it would have no width, and without grow its name is
	-- centred over the line under it.
	local open_line = ui.style(ui.row({ open }), { spacing = "none" })
	local tokens = run.tokens
	local status_piece = ui.style(ui.text(kit.run_label(run.status)), {
		text = "caption",
		tone = kit.run_tone(run.status),
	})

	if compact then
		-- The name beside its tokens and status, over a line for where
		-- the run is: on one line with them it wrapped out of the row.
		local name_row = ui.style(
			ui.row({
				open,
				ui.style(ui.text(tokens), { text = "mono" }),
				status_piece,
			}),
			{ align = "center", spacing = "small" }
		)
		return ui.style(
			ui.stack({ name_row, ui.style(ui.text(run.subtitle), { text = "caption" }) }),
			{ spacing = "none" }
		)
	end

	local run_col = ui.style(
		ui.stack({
			open_line,
			ui.style(ui.text(run.subtitle), { text = "caption" }),
		}),
		{ spacing = "none", grow = true }
	)
	local project_name = if type(run.project) == "string" and #run.project > 0 then run.project else "—"
	local tokens_col = ui.style(
		ui.row({ ui.style(ui.text(tokens), { text = "mono" }) }),
		{ justify = "end", max_width = TOKENS_COL_WIDTH, align = "center" }
	)
	local status_col = ui.style(
		ui.row({ status_piece }),
		{ justify = "end", max_width = STATUS_COL_WIDTH, align = "center" }
	)
	return ui.style(
		ui.row({
			run_col,
			ui.style(ui.text(project_name), { text = "caption", grow = true }),
			tokens_col,
			status_col,
		}),
		{ spacing = "normal", align = "center" }
	)
end

local function table_head(): heiko.Piece
	local tokens_col = ui.style(
		ui.row({ ui.style(ui.text("Tokens"), { text = "caption" }) }),
		{ justify = "end", max_width = TOKENS_COL_WIDTH, align = "center" }
	)
	local status_col = ui.style(
		ui.row({ ui.style(ui.text("Status"), { text = "caption" }) }),
		{ justify = "end", max_width = STATUS_COL_WIDTH, align = "center" }
	)
	return ui.style(
		ui.row({
			ui.style(ui.text("Run"), { text = "caption", grow = true }),
			ui.style(ui.text("Project"), { text = "caption", grow = true }),
			tokens_col,
			status_col,
		}),
		{ spacing = "normal", align = "center" }
	)
end

local function render(
	page: heiko.History,
	window: heiko.Window,
	_nav: heiko.Navigation
): heiko.Piece
	local state = (window :: any).state
	local history_page: heiko.History = (state and state.history) or page
	local compact = window.viewport.width < 720
	local title_items: { heiko.Piece } = { kit.heading("History") }
	if history_page.count > 0 then
		local count_label = if history_page.count == 1
			then "1 run"
			else string.format("%d runs", history_page.count)
		table.insert(title_items, kit.caption(count_label))
	end
	local title_row = kit.between(title_items, "normal", "center")
	local header: heiko.Piece = if not compact and history_page.count > 0
		then ui.style(ui.stack({ title_row, table_head() }), { spacing = "small" })
		else title_row
	local body = kit.virtual_list({
		key = "history-runs",
		count = history_page.count,
		revision = history_page.revision,
		-- A phone's row holds a 44 px button over its line of details.
		row_height = if compact then 68 else 56,
		start = history_page.start,
		rows = history_page.rows,
		anchor_index = history_page.anchor_index,
		locate = function(anchor: string): number?
			for i, item in history_page.rows do
				if item.id == anchor then
					return history_page.start + i - 1
				end
			end
			if type(history_page.selected_run) == "string" and #history_page.selected_run > 0 then
				for i, item in history_page.rows do
					if item.id == history_page.selected_run then
						return history_page.start + i - 1
					end
				end
			end
			return history_page.anchor_index
		end,
		viewport = window.virtual_lists["history-runs"],
		empty = ui.style(ui.text("No runs yet."), { tone = "neutral" }),
		render_row = function(run: heiko.HistoryRow)
			return { id = run.id, content = row_piece(run, history_page, compact) }
		end,
	})
	return ui.with_header(header, body)
end

return table.freeze({ render = render })
