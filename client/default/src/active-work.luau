--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_row(
	row: heiko.ActiveWorkRow,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local open_btn = ui.style(
		ui.button(
			row.title,
			nav.active_work({
				kind = "open",
				run = row.run,
				project = row.project,
			}),
			"active-run-" .. row.run
		),
		{ tone = row.tone }
	)
	local context_text = ui.style(ui.text(row.context), { text = "caption" })

	local control: heiko.Piece
	if row.live and row.cancelling then
		control = ui.style(ui.text("Cancelling…"), { text = "caption" })
	elseif row.live then
		control = ui.button(
			"Stop",
			nav.active_work({ kind = "stop", run = row.run }),
			"active-stop-" .. row.run
		)
	else
		control = ui.button(
			"Close",
			nav.active_work({ kind = "close", run = row.run }),
			"active-close-" .. row.run
		)
	end

	if compact then
		return ui.style(
			ui.stack({ open_btn, context_text, control }),
			{ spacing = "none" }
		)
	end

	local line: { heiko.Piece } = {
		ui.style(ui.stack({ open_btn, context_text }), { spacing = "none" }),
	}
	if row.unread_label and row.unread_label ~= "" then
		table.insert(line, ui.style(ui.text(row.unread_label), { text = "caption" }))
	end
	table.insert(line, control)
	return ui.style(ui.row(line), { spacing = "small" })
end

local function render(
	view: heiko.ActiveWork,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local header = ui.style(ui.text(view.title), { text = "heading" })

	if #view.lanes == 0 then
		return ui.with_header(
			header,
			ui.style(ui.text(view.empty_message), { tone = "neutral" })
		)
	end

	local body_items: { heiko.Piece } = {}
	for _, lane in view.lanes do
		local section_items: { heiko.Piece } = {
			ui.style(
				ui.text(string.format("%s (%d)", lane.title, lane.count)),
				{
					text = "caption",
					tone = if lane.accent then "warn" else "neutral",
				}
			),
		}
		for _, row in lane.rows do
			table.insert(section_items, render_row(row, compact, nav))
		end
		table.insert(body_items, ui.style(ui.stack(section_items), { spacing = "small" }))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

return table.freeze({ render = render })
