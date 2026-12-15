--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function row_piece(run: heiko.HistoryRow, page: heiko.History): heiko.Piece
	local open = ui.style(
		ui.button(
			run.title,
			dispatch({
				kind = "history_open",
				run = run.id,
				project = page.project,
				revision = page.revision,
			}),
			"open"
		),
		{ selected = run.selected }
	)
	local header = kit.between({ open, kit.caption(run.meta) }, "small")
	return kit.stack({ header, kit.caption(run.subtitle) }, "none")
end

local function render(
	page: heiko.History,
	window: heiko.Window,
	_nav: heiko.Navigation
): heiko.Piece
	local state = (window :: any).state
	local history_page: heiko.History = (state and state.history) or page
	local title = kit.between({ kit.heading("History") })
	local body = kit.virtual_list({
		key = "history-runs",
		count = history_page.count,
		revision = history_page.revision,
		row_height = 56,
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
			return { id = run.id, content = row_piece(run, history_page) }
		end,
	})
	return ui.with_header(title, body)
end

return table.freeze({ render = render })
