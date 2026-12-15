--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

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
	local context_text = kit.caption(row.context)

	local control: heiko.Piece
	if row.live and row.cancelling then
		control = kit.caption("Cancelling…")
	elseif row.live then
		control = ui.button("Stop", nav.active_work({ kind = "stop", run = row.run }), "active-stop-" .. row.run)
	else
		control = ui.button("Close", nav.active_work({ kind = "close", run = row.run }), "active-close-" .. row.run)
	end

	if compact then
		return kit.stack({ open_btn, context_text, control }, "none")
	end

	local line: { heiko.Piece } = { kit.stack({ open_btn, context_text }, "none") }
	local unread = kit.non_empty(row.unread_label)
	if unread then
		table.insert(line, kit.caption(unread))
	end
	table.insert(line, control)
	return kit.row(line, "small")
end

local function render(
	view: heiko.ActiveWork,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local header = kit.heading(view.title)

	if #view.lanes == 0 then
		return ui.with_header(header, ui.style(ui.text(view.empty_message), { tone = "neutral" }))
	end

	local body_items: { heiko.Piece } = {}
	for _, lane in view.lanes do
		local section_items: { heiko.Piece } = {
			kit.caption(string.format("%s (%d)", lane.title, lane.count), if lane.accent then "warn" else "neutral"),
		}
		for _, row in lane.rows do
			table.insert(section_items, render_row(row, compact, nav))
		end
		table.insert(body_items, kit.stack(section_items, "small"))
	end

	return ui.with_header(header, kit.stack(body_items, "normal"))
end

return table.freeze({ render = render })
