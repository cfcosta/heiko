--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_pending_row(
	steer: heiko.RunSteer,
	row: heiko.PendingSteerRow,
	nav: heiko.Navigation
): heiko.Piece
	local items: { heiko.Piece } = {}
	if row.text ~= "" then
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
				nav.run_steer({
					kind = "recover_steer",
					run = steer.run,
					steer_id = row.id,
					revision = steer.revision,
				}),
				"steer-recover-" .. id_str
			)
		)
		table.insert(
			meta,
			ui.button(
				"Dismiss",
				nav.run_steer({
					kind = "dismiss_steer",
					run = steer.run,
					steer_id = row.id,
					revision = steer.revision,
				}),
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

local function render_pending(steer: heiko.RunSteer, nav: heiko.Navigation): { heiko.Piece }
	local rows: { heiko.Piece } = {}
	for _, row in steer.pending do
		table.insert(rows, render_pending_row(steer, row, nav))
	end
	return rows
end

local function render_cancel(steer: heiko.RunSteer, nav: heiko.Navigation): heiko.Piece?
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
					nav.run_steer({
						kind = "cancel_run",
						run = steer.run,
						revision = steer.revision,
					}),
					"run-steer-cancel"
				),
				{ variant = "danger", accessible_name = "Cancel run" }
			),
		}),
		{ justify = "end", spacing = "small" }
	)
end

local function render_ended(steer: heiko.RunSteer, nav: heiko.Navigation): heiko.Piece?
	local ended = steer.ended
	if ended == nil then
		return nil
	end

	local actions: { heiko.Piece } = {}
	if ended.parent_run ~= nil then
		table.insert(
			actions,
			ui.style(
				ui.button(
					"Open parent run",
					nav.run_steer({
						kind = "open_parent_run",
						run = ended.parent_run,
						revision = steer.revision,
					}),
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
				nav.run_steer({
					kind = "start_new_run",
					revision = steer.revision,
				}),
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

local function render(steer: heiko.RunSteer, nav: heiko.Navigation): heiko.Piece?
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
