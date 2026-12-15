--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_pending_row(
	steer: any,
	row: any
): heiko.Piece
	local items: { heiko.Piece } = {}
	if type(row.text) == "string" and #row.text > 0 then
		table.insert(items, ui.style(ui.text(row.text), { text = "body" }))
	end
	for _, label in row.image_labels do
		table.insert(items, ui.style(ui.text(label), { text = "caption" }))
	end

	local status_piece: heiko.Piece
	if row.status.kind == "sending" then
		status_piece = ui.style(ui.text("Sending…"), { text = "caption" })
	elseif row.status.kind == "queued" then
		status_piece = ui.style(ui.text("Queued · waiting for agent"), { text = "caption", tone = "info" })
	elseif row.status.kind == "cancelled" then
		status_piece = ui.style(ui.text("Not read · the run was cancelled"), { text = "caption", tone = "bad" })
	else
		status_piece = ui.style(ui.text(row.status.error), { text = "caption", tone = "bad" })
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

	table.insert(items, ui.style(ui.row(meta), { spacing = "small" }))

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
					ui.style(ui.text("Cancelling…"), { text = "caption" }),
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
					ui.style(ui.text("Offline · steering and cancel unavailable"), { text = "caption", tone = "warn" }),
				},
			},
			{ spacing = "small" }
		)
	end
	if not steer.can_cancel then
		return nil
	end
	return ui.style(
		ui.row({
			ui.style(
				ui.button(
					"Stop run",
					{
						kind = "run_steer_cancel_run",
						run = steer.run,
					},
					"run-steer-cancel"
				),
				{ variant = "danger", accessible_name = "Cancel run" }
			),
		}),
		{ justify = "end", spacing = "small" }
	)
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
				ui.style(ui.text(ended.headline), { text = "body" }),
				ui.style(ui.row(actions), { spacing = "small" }),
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
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	render_pending = render_pending,
	render_cancel = render_cancel,
	render_ended = render_ended,
	render = render,
})
