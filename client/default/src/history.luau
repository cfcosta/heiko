--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function row_piece(run: heiko.HistoryRow, nav: heiko.Navigation): heiko.Piece
	local open = ui.style(
		ui.button(run.title, nav.history({ kind = "open", run = run.id }), "open"),
		{ selected = run.selected }
	)
	local header = kit.between({ open, kit.caption(run.meta) }, "small")
	return kit.stack({ header, kit.caption(run.subtitle) }, "none")
end

local function render(
	page: heiko.History,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local title = kit.between({ kit.heading("History") })
	local body = kit.virtual_list({
		key = "history-runs",
		count = page.count,
		revision = page.revision,
		row_height = 56,
		start = page.start,
		rows = page.rows,
		anchor_index = page.anchor_index,
		viewport = window.virtual_lists["history-runs"],
		empty = ui.style(ui.text("No runs yet."), { tone = "neutral" }),
		render_row = function(run: heiko.HistoryRow)
			return { id = run.id, content = row_piece(run, nav) }
		end,
	})
	return ui.with_header(title, body)
end

return table.freeze({ render = render })
