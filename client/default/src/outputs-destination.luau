--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_row_controls(
	row: heiko.OutputsSaveRowState,
	view: heiko.OutputsDestination,
	compact: boolean
): heiko.Piece
	local items: { heiko.Piece } = {}
	local can_offer_save = view.connection == "connected" and row.can_save and view.pending_confirm == nil

	if row.status.kind == "saving" then
		table.insert(
			items,
			ui.style(
				ui.text("Saving to " .. view.destination_label .. "…"),
				{ text = "caption", tone = "info" }
			)
		)
	elseif row.status.kind == "saved" then
		table.insert(
			items,
			ui.style(
				ui.text(
					string.format(
						"Saved to %s on %s (v%d)",
						row.status.label,
						row.status.host_label,
						row.status.version
					)
				),
				{ text = "caption", tone = "good" }
			)
		)
		if can_offer_save then
			table.insert(
				items,
				ui.button(
					"Save on " .. view.host_label,
					{
						kind = "outputs_destination_request_save",
						key = row.key,
						run = row.run,
						path = row.path,
						version = row.version,
						host_id = view.host_id,
						revision = view.revision,
					},
					"outputs-save-" .. row.key
				)
			)
		end
	elseif row.status.kind == "needs_review" then
		table.insert(
			items,
			ui.style(
				ui.text("Needs review on " .. view.host_label .. ": " .. row.status.message),
				{ text = "caption", tone = "warn" }
			)
		)
		if can_offer_save then
			table.insert(
				items,
				ui.button(
					"Retry save on " .. view.host_label,
					{
						kind = "outputs_destination_retry_save",
						key = row.key,
						run = row.run,
						path = row.path,
						version = row.version,
						host_id = view.host_id,
						revision = view.revision,
					},
					"outputs-retry-" .. row.key
				)
			)
		end
	elseif row.status.kind == "failed" then
		table.insert(
			items,
			ui.style(
				ui.text("Save failed: " .. row.status.message),
				{ text = "caption", tone = "bad" }
			)
		)
		if can_offer_save then
			table.insert(
				items,
				ui.button(
					"Retry save on " .. view.host_label,
					{
						kind = "outputs_destination_retry_save",
						key = row.key,
						run = row.run,
						path = row.path,
						version = row.version,
						host_id = view.host_id,
						revision = view.revision,
					},
					"outputs-retry-" .. row.key
				)
			)
		end
	else
		if can_offer_save then
			table.insert(
				items,
				ui.button(
					"Save on " .. view.host_label,
					{
						kind = "outputs_destination_request_save",
						key = row.key,
						run = row.run,
						path = row.path,
						version = row.version,
						host_id = view.host_id,
						revision = view.revision,
					},
					"outputs-save-" .. row.key
				)
			)
		elseif view.connection == "offline" then
			table.insert(
				items,
				ui.style(
					ui.text(if compact then "Save unavailable offline (not saved on this phone)" else "Save unavailable offline"),
					{ text = "caption", tone = "warn" }
				)
			)
		elseif view.connection == "denied" then
			table.insert(
				items,
				ui.style(
					ui.text("Save unavailable (permission denied)"),
					{ text = "caption", tone = "bad" }
				)
			)
		end
	end

	return ui.style(ui.stack(items), { spacing = "none" })
end

local function render(
	view: heiko.OutputsDestination,
	window: heiko.Window,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren
): heiko.Piece
	local state_view = (window :: any).state and (window :: any).state.outputs_destination
	local active_view: heiko.OutputsDestination = if state_view ~= nil then state_view else view
	local compact = window.viewport.width < 720
	local sections: { heiko.Piece } = {}

	if active_view.connection == "offline" then
		table.insert(
			sections,
			ui.style(
				ui.text(
					"Offline · Save unavailable — "
						.. active_view.destination_label
						.. " cannot be reached (not queued offline)"
				),
				{ text = "caption", tone = "warn" }
			)
		)
	elseif active_view.connection == "denied" then
		table.insert(
			sections,
			ui.style(
				ui.text("Save unavailable — access to " .. active_view.destination_label .. " is denied"),
				{ text = "caption", tone = "bad" }
			)
		)
	else
		table.insert(
			sections,
			ui.style(
				ui.text("Saves to " .. active_view.destination_label .. (if compact then " (not this phone)" else "")),
				{ text = "caption", tone = "neutral" }
			)
		)
	end

	local confirm = active_view.pending_confirm
	if confirm ~= nil then
		local confirm_items: { heiko.Piece } = {
			ui.style(
				ui.text(
					string.format(
						"Save %s (v%d) to %s?",
						confirm.path,
						confirm.version,
						confirm.destination_label
					)
				),
				{ tone = "info" }
			),
			ui.style(
				ui.text("Saves to " .. confirm.destination_label .. (if compact then " (not this phone)" else "")),
				{ text = "caption" }
			),
		}

		local confirm_actions: { heiko.Piece } = {}
		if active_view.connection == "connected" then
			table.insert(
				confirm_actions,
				ui.style(
					ui.button(
						"Save on " .. confirm.host_label,
						{
							kind = "outputs_destination_confirm_save",
							operation_id = confirm.operation_id,
							host_id = confirm.host_id,
							key = confirm.row_key,
							version = confirm.version,
							revision = active_view.revision,
						},
						"outputs-btn-confirm-save"
					),
					{
						variant = "primary",
						accessible_name = "Confirm save to " .. confirm.destination_label,
					}
				)
			)
		end
		table.insert(
			confirm_actions,
			ui.style(
				ui.button(
					"Cancel",
					{
						kind = "outputs_destination_cancel_confirm",
						key = confirm.row_key,
						version = confirm.version,
						revision = active_view.revision,
					},
					"outputs-cancel-confirm"
				),
				{ accessible_name = "Cancel save" }
			)
		)
		local action_group = if compact
			then ui.style(ui.stack(confirm_actions), { spacing = "small" })
			else ui.style(ui.row(confirm_actions), { spacing = "small" })
		table.insert(confirm_items, action_group)
		table.insert(sections, ui.style(ui.stack(confirm_items), { spacing = "small" }))
	end

	for _, row in active_view.rows do
		local row_header = ui.style(
			ui.text(string.format("%s · v%d", row.path, row.version)),
			{ text = "caption" }
		)
		local row_controls = render_row_controls(row, active_view, compact)
		table.insert(
			sections,
			ui.style(ui.stack({ row_header, row_controls }), { spacing = "none" })
		)
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

return table.freeze({ render = render })
