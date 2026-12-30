--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type SaveStatus = { kind: "idle" } | { kind: "saving" }
	| { kind: "saved", label: string } | { kind: "needs_review", message: string }
type OutputsSaveRowState = { key: string, path: string, version: number, status: SaveStatus }
type OutputsDestination = {
	revision: string, host_label: string, destination_label: string, connection: "connected" | "offline" | "denied",
	rows: { OutputsSaveRowState }, pending_confirm: { operation_id: string, path: string, version: number }?,
}

local function render_row_controls(
	row: OutputsSaveRowState,
	view: OutputsDestination,
	compact: boolean
): heiko.Piece
	local items: { heiko.Piece } = {}
	local status = row.status

	if status.kind == "saving" then
		return kit.caption("Saving to " .. view.destination_label .. "…", "info")
	elseif status.kind == "saved" then
		local receipt = string.format("Saved to %s on %s (v%d)", status.label, view.host_label, row.version)
		table.insert(items, kit.caption(receipt, "good"))
	elseif status.kind == "needs_review" then
		local warning = "Needs review on " .. view.host_label .. ": " .. status.message
		table.insert(items, kit.caption(warning, "warn"))
	end

	if view.connection == "connected" and view.pending_confirm == nil then
		local label = if status.kind == "needs_review" then "Retry save on " else "Save on "
		table.insert(items, ui.button(
			label .. view.host_label,
			{ kind = "outputs_destination_request_save", key = row.key, revision = view.revision },
			"outputs-save-" .. row.key
		))
	elseif status.kind == "idle" and view.connection == "offline" then
		local offline = if compact then "Save unavailable offline (not saved on this phone)" else "Save unavailable offline"
		table.insert(items, kit.caption(offline, "warn"))
	elseif status.kind == "idle" and view.connection == "denied" then
		table.insert(items, kit.caption("Save unavailable (permission denied)", "bad"))
	end

	return kit.stack(items, "none")
end

local function render(
	view: OutputsDestination,
	window: heiko.Window,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren
): heiko.Piece
	local state_view = window.state.outputs_destination
	local active_view: OutputsDestination = if state_view ~= nil then state_view else view
	local compact = window.viewport.width < 720
	local sections: { heiko.Piece } = {}

	if active_view.connection == "offline" then
		table.insert(
			sections,
			kit.caption(
				"Offline · Save unavailable — "
					.. active_view.destination_label
					.. " cannot be reached",
				"warn"
			)
		)
	elseif active_view.connection == "denied" then
		table.insert(
			sections,
			kit.caption("Save unavailable — access to " .. active_view.destination_label .. " is denied", "bad")
		)
	else
		table.insert(
			sections,
			kit.caption(
				"Saves to " .. active_view.destination_label .. (if compact then " (not this phone)" else ""),
				"neutral"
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
						active_view.destination_label
					)
				),
				{ tone = "info" }
			),
			kit.caption("Saves to " .. active_view.destination_label .. (if compact then " (not this phone)" else "")),
		}

		local confirm_actions = {
			ui.style(ui.button(
				"Save on " .. active_view.host_label,
				{
					kind = "outputs_destination_confirm_save",
					operation_id = confirm.operation_id,
					revision = active_view.revision,
				},
				"outputs-btn-confirm-save"
			), { variant = "primary", accessible_name = "Confirm save to " .. active_view.destination_label }),
			ui.style(ui.button(
				"Cancel",
				{
					kind = "outputs_destination_cancel_confirm",
					operation_id = confirm.operation_id,
					revision = active_view.revision,
				},
				"outputs-cancel-confirm"
			), { accessible_name = "Cancel save" }),
		}
		table.insert(confirm_items, kit.actions(confirm_actions, compact))
		table.insert(sections, kit.stack(confirm_items, "small"))
	end

	for _, row in active_view.rows do
		local row_header = kit.caption(string.format("%s · v%d", row.path, row.version))
		local row_controls = render_row_controls(row, active_view, compact)
		table.insert(
			sections,
			kit.stack({ row_header, row_controls }, "none")
		)
	end

	return kit.stack(sections, "small")
end

return table.freeze({ render = render })
