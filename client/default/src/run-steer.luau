--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render_pending_row(
	steer: any,
	row: any
): heiko.Piece
	local items: { heiko.Piece } = {}
	if #row.text > 0 then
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
	if row.status.kind == "cancelled" or row.status.kind == "failed" then
		local id_str = row.request
		table.insert(
			meta,
			ui.button(
				"Restore to composer",
				{
					kind = "run_steer_recover",
					run = steer.run,
					request = row.request,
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
					request = row.request,
				},
				"steer-dismiss-" .. id_str
			)
		)
	end

	table.insert(items, kit.row(meta, "small"))

	return ui.style(
		{
			piece = "stack",
			key = "pending-steer-" .. row.request,
			children = items,
		},
		{ spacing = "small" }
	)
end

local function render_ended(reason: string): heiko.Piece
	local start = ui.style(
		ui.button("New run", { kind = "run_steer_start_new_run" }, "run-ended-new-run-btn"),
		{ variant = "primary", selected = true }
	)

	return ui.style(
		{
			piece = "stack",
			key = "run-ended-bar",
			children = {
				kit.body(reason),
				start,
			},
		},
		{ spacing = "small" }
	)
end

local function render(chrome: any): heiko.Piece?
	local items: { heiko.Piece } = {}
	for _, row in chrome.pending do
		table.insert(items, render_pending_row(chrome, row))
	end
	if chrome.control.kind == "ended" then
		table.insert(items, render_ended(chrome.control.reason))
	elseif chrome.control.kind == "offline" then
		table.insert(items, kit.caption("Offline · steering and cancel unavailable", "warn"))
	end
	return if #items > 0 then kit.stack(items, "small") else nil
end

return table.freeze({ render = render })
