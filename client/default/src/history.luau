--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function caption(text: string): heiko.Piece
	return ui.style(ui.text(text), { text = "caption" })
end

local function row_piece(run: heiko.HistoryRow, nav: heiko.Navigation): heiko.Piece
	local open = ui.style(
		ui.button(run.title, nav.history({ kind = "open", run = run.id }), "open"),
		{ selected = run.selected }
	)
	local header = ui.style(
		ui.row({ open, caption(run.meta) }),
		{ justify = "between", spacing = "small" }
	)
	return ui.style(
		ui.stack({ header, caption(run.subtitle) }),
		{ spacing = "none" }
	)
end

local function render(
	page: heiko.History,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local title = ui.style(
		ui.row({ ui.style(ui.text("History"), { text = "heading" }) }),
		{ justify = "between" }
	)
	if page.count == 0 then
		return ui.with_header(title, ui.style(ui.text("No runs yet."), { tone = "neutral" }))
	end
	local source: heiko.VirtualSource = {
		key = "history-runs",
		count = page.count,
		revision = page.revision,
		row_height = 56,
		locate = function(_)
			return page.anchor_index
		end,
		read_rows = function(start, length)
			local rows: { heiko.VirtualRow } = {}
			for index = start, start + length - 1 do
				local run = page.rows[index - page.start + 1]
				if run then
					table.insert(rows, { id = run.id, content = row_piece(run, nav) })
				end
			end
			return { revision = page.revision, rows = rows }
		end,
	}
	return ui.with_header(title, ui.virtual_list(source, window.virtual_lists[source.key]))
end

return table.freeze({ render = render })
