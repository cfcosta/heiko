--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type SaveStatus = { kind: "idle" } | { kind: "saving" }
	| { kind: "saved", label: string } | { kind: "needs_review", message: string }
type OutputsSaveRowState = { key: string, path: string, version: number, status: SaveStatus }
export type OutputsDestination = {
	revision: string, host_label: string, destination_label: string, connection: "connected" | "offline" | "denied",
	rows: { OutputsSaveRowState }, pending_confirm: { operation_id: string, path: string, version: number }?,
}

-- Where the outputs are saved, or why they cannot be.
local function render_place(view: OutputsDestination, compact: boolean): heiko.Piece
	local place = view.destination_label
	if view.connection == "offline" then
		return kit.caption("Offline · Save unavailable — " .. place .. " cannot be reached", "warn")
	elseif view.connection == "denied" then
		return kit.caption("Save unavailable — access to " .. place .. " is denied", "bad")
	end
	return kit.caption("Saves to " .. place .. (if compact then " (not this phone)" else ""), "neutral")
end

-- What the output `key` says about being saved, and the button that saves
-- it. Either is absent where there is nothing to say or to press.
local function render_row(view: OutputsDestination, key: string): (heiko.Piece?, heiko.Piece?)
	for _, row in view.rows do
		if row.key ~= key then
			continue
		end
		local status = row.status
		if status.kind == "saving" then
			return kit.caption("Saving to " .. view.destination_label .. "…", "info"), nil
		end
		local said: heiko.Piece? = nil
		if status.kind == "saved" then
			said = kit.caption(string.format("Saved to %s on %s (v%d)", status.label, view.host_label, row.version), "good")
		elseif status.kind == "needs_review" then
			said = kit.caption("Needs review on " .. view.host_label .. ": " .. status.message, "warn")
		end
		if view.connection ~= "connected" or view.pending_confirm ~= nil then
			return said, nil
		end
		local label = if status.kind == "needs_review" then "Retry save on " else "Save on "
		local save = kit.button(
			label .. view.host_label,
			{ kind = "outputs_destination_request_save", key = row.key, revision = view.revision },
			"outputs-save-" .. row.key,
			"secondary"
		)
		return said, save
	end
	return nil, nil
end

-- The question before a file is written, while one waits for its answer.
local function render_confirm(view: OutputsDestination, compact: boolean): heiko.Piece?
	local confirm = view.pending_confirm
	if confirm == nil then
		return nil
	end
	local question = string.format("Save %s (v%d) to %s?", confirm.path, confirm.version, view.destination_label)
	local actions = {
		ui.style(
			ui.button("Save on " .. view.host_label, {
				kind = "outputs_destination_confirm_save",
				operation_id = confirm.operation_id,
				revision = view.revision,
			}, "outputs-btn-confirm-save"),
			{ variant = "primary", accessible_name = "Confirm save to " .. view.destination_label }
		),
		ui.style(
			ui.button("Cancel", {
				kind = "outputs_destination_cancel_confirm",
				operation_id = confirm.operation_id,
				revision = view.revision,
			}, "outputs-cancel-confirm"),
			{ variant = "secondary", accessible_name = "Cancel save" }
		),
	}
	return kit.card({ kit.body(question), kit.actions(actions, compact) }, "normal")
end

return table.freeze({
	render_place = render_place,
	render_row = render_row,
	render_confirm = render_confirm,
})
