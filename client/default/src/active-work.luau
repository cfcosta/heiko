--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Row = {
	run: string, title: string, context: string, status: kit.RunWord,
	unread_label: string?, control: heiko.RunControls,
}
type Lane = { title: string, count: number, accent: boolean, rows: { Row } }
type ActiveWork = { title: string, empty_message: string, lanes: { Lane } }

local function render_row(row: Row, compact: boolean): heiko.Piece
	local open_btn = ui.style(
		ui.button(
			row.title,
			kit.dispatch({
				kind = "active_work_open",
				run = row.run,
			}),
			"active-run-" .. row.run
		),
		{
			variant = "ghost",
			mark = row.status,
			grow = true,
		}
	)
	-- The button grows along a row of its own: straight in the stack
	-- below it would have no width, and without grow its label would
	-- centre over the metadata line beneath it.
	local open_line = kit.row({ open_btn }, "none")
	local context_text = kit.caption(row.context)
	local unread = kit.non_empty(row.unread_label)

	local control: heiko.Piece
	if row.control.kind == "cancelling" then
		control = kit.caption("Cancelling…")
	elseif row.control.kind == "offline" then
		control = kit.caption("Offline")
	elseif row.control.kind == "live" then
		control = ui.style(
			ui.button(
				"Stop",
				kit.dispatch({ kind = "active_work_stop", run = row.run }),
				"active-stop-" .. row.run
			),
			{ variant = "ghost" }
		)
	else
		control = ui.style(
			ui.button(
				"Close",
				kit.dispatch({ kind = "active_work_close", run = row.run }),
				"active-close-" .. row.run
			),
			{ variant = "ghost" }
		)
	end

	if compact then
		local top_row = ui.style(
			ui.row({ open_btn, control }),
			{ justify = "between", align = "center", spacing = "small" }
		)
		local meta: heiko.Piece = if unread
			then ui.style(
				ui.row({ context_text, kit.caption(unread, "warn") }),
				{ justify = "between", align = "center", spacing = "small" }
			)
			else context_text
		return ui.style(
			ui.stack({ top_row, meta }),
			{ surface = "inset", spacing = "none" }
		)
	end

	local left_col = ui.style(
		ui.stack({ open_line, context_text }),
		{ spacing = "none", grow = true }
	)
	local trailing: heiko.Piece = if unread
		then ui.style(
			ui.row({ kit.caption(unread, "warn"), control }),
			{ spacing = "small", align = "center" }
		)
		else control
	return ui.style(
		ui.row({ left_col, trailing }),
		{ surface = "inset", justify = "between", align = "center", spacing = "normal" }
	)
end

local function render_lane_header(lane: Lane): heiko.Piece
	local label = string.format("%s (%d)", lane.title, lane.count)
	local tone: kit.Tone = if lane.accent then "warn" else "neutral"
	return ui.style(
		ui.row({ kit.caption(label, tone) }),
		{ surface = "table_head", spacing = "normal", align = "center" }
	)
end

local function render(
	active: ActiveWork,
	window: heiko.Window,
	_nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local header = kit.heading(active.title)

	if #active.lanes == 0 then
		return ui.with_header(header, ui.style(ui.text(active.empty_message), { tone = "neutral" }))
	end

	local body_items: { heiko.Piece } = {}
	for _, lane in active.lanes do
		local row_items: { heiko.Piece } = {}
		for _, row in lane.rows do
			table.insert(row_items, render_row(row, compact))
		end
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					render_lane_header(lane),
					kit.stack(row_items, "none"),
				}),
				{ spacing = "none" }
			)
		)
	end

	return ui.with_header(header, kit.stack(body_items, "large"))
end

return table.freeze({ render = render })
