--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render_row(
	row: heiko.ActiveWorkRow,
	compact: boolean
): heiko.Piece
	local open_btn = ui.style(
		ui.button(
			row.title,
			dispatch({
				kind = "active_work_open",
				run = row.run,
				project = row.project,
			}),
			"active-run-" .. row.run
		),
		{ tone = kit.run_tone(row.status) }
	)
	local context_text = kit.caption(row.context)

	local control: heiko.Piece
	if row.live and row.cancelling then
		control = kit.caption("Cancelling…")
	elseif row.live then
		control = ui.button(
			"Stop",
			dispatch({ kind = "active_work_stop", run = row.run }),
			"active-stop-" .. row.run
		)
	else
		control = ui.button(
			"Close",
			dispatch({ kind = "active_work_close", run = row.run }),
			"active-close-" .. row.run
		)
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
	_nav: heiko.Navigation
): heiko.Piece
	local state = (window :: any).state
	local active: heiko.ActiveWork = (state and state.active_work) or view
	local compact = window.viewport.width < 720
	local header = kit.heading(active.title)

	if #active.lanes == 0 then
		return ui.with_header(header, ui.style(ui.text(active.empty_message), { tone = "neutral" }))
	end

	local body_items: { heiko.Piece } = {}
	for _, lane in active.lanes do
		local section_items: { heiko.Piece } = {
			kit.caption(string.format("%s (%d)", lane.title, lane.count), if lane.accent then "warn" else "neutral"),
		}
		for _, row in lane.rows do
			table.insert(section_items, render_row(row, compact))
		end
		table.insert(body_items, kit.stack(section_items, "small"))
	end

	return ui.with_header(header, kit.stack(body_items, "normal"))
end

return table.freeze({ render = render })
