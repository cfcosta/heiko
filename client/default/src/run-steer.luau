--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render_pending_row(
	steer: any,
	row: any
): heiko.Piece
	local items: { heiko.Piece } = {}
	if type(row.text) == "string" and #row.text > 0 then
		table.insert(items, kit.body(row.text))
	end
	for _, label in row.image_labels do
		table.insert(items, kit.caption(label))
	end

	local status_piece: heiko.Piece
	if row.status.kind == "sending" then
		status_piece = kit.caption("Sending…")
	elseif row.status.kind == "queued" then
		status_piece = kit.caption("Queued · waiting for agent", "info")
	elseif row.status.kind == "cancelled" then
		status_piece = kit.caption("Not read · the run was cancelled", "bad")
	else
		status_piece = kit.caption(row.status.error, "bad")
	end

	local meta: { heiko.Piece } = { status_piece }
	if row.recoverable then
		local id_str = tostring(row.id)
		table.insert(
			meta,
			ui.button(
				"Restore to composer",
				{
					kind = "run_steer_recover",
					run = steer.run,
					steer_id = row.id,
				},
				"steer-recover-" .. id_str
			)
		)
		table.insert(
			meta,
			ui.button(
				"Dismiss",
				{
					kind = "run_steer_dismiss",
					run = steer.run,
					steer_id = row.id,
				},
				"steer-dismiss-" .. id_str
			)
		)
	end

	table.insert(items, kit.row(meta, "small"))

	return ui.style(
		{
			piece = "stack",
			key = "pending-steer-" .. tostring(row.id),
			children = items,
		},
		{ spacing = "small" }
	)
end

local function render_pending(steer: any, _nav: heiko.Navigation?): { heiko.Piece }
	local rows: { heiko.Piece } = {}
	for _, row in steer.pending do
		table.insert(rows, render_pending_row(steer, row))
	end
	return rows
end

local function render_cancel(steer: any, _nav: heiko.Navigation?): heiko.Piece?
	if steer.ended ~= nil then
		return nil
	end
	if steer.cancelling then
		return ui.style(
			{
				piece = "row",
				key = "run-steer-cancelling",
				children = {
					kit.caption("Cancelling…"),
				},
			},
			{ spacing = "small" }
		)
	end
	if steer.offline then
		return ui.style(
			{
				piece = "row",
				key = "run-steer-offline",
				children = {
					kit.caption("Offline · steering and cancel unavailable", "warn"),
				},
			},
			{ spacing = "small" }
		)
	end
	if not steer.can_cancel then
		return nil
	end
	-- Run cancellation already lives in the top-right run header ("Cancel the run").
	return nil
end

local function render_ended(steer: any, _nav: heiko.Navigation?): heiko.Piece?
	local ended = steer.ended
	if ended == nil then
		return nil
	end

	local actions: { heiko.Piece } = {}
	if type(ended.parent_run) == "string" and #ended.parent_run > 0 then
		table.insert(
			actions,
			ui.style(
				ui.button(
					"Open parent run",
					{
						kind = "run_steer_open_parent",
						run = ended.parent_run,
					},
					"run-ended-open-parent-btn"
				),
				{ variant = "secondary" }
			)
		)
	end
	table.insert(
		actions,
		ui.style(
			ui.button(
				"New run",
				{
					kind = "run_steer_start_new_run",
				},
				"run-ended-new-run-btn"
			),
			{ variant = "primary", selected = true }
		)
	)

	return ui.style(
		{
			piece = "stack",
			key = "run-ended-bar",
			children = {
				kit.body(ended.headline),
				kit.row(actions, "small"),
			},
		},
		{ spacing = "small" }
	)
end

local function render(steer_arg: any, nav: heiko.Navigation?, window: any?): heiko.Piece?
	local steer = if window and window.state and window.state.run_steer ~= nil
		then window.state.run_steer
		else steer_arg
	local items = render_pending(steer, nav)
	local cancel_control = render_cancel(steer, nav)
	if cancel_control ~= nil then
		table.insert(items, cancel_control)
	end
	local ended_bar = render_ended(steer, nav)
	if ended_bar ~= nil then
		table.insert(items, ended_bar)
	end
	if #items == 0 then
		return nil
	end
	return kit.stack(items, "small")
end

return table.freeze({
	render_pending = render_pending,
	render_cancel = render_cancel,
	render_ended = render_ended,
	render = render,
})
