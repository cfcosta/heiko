--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_control(extract: heiko.WorkspaceExtract, nav: heiko.Navigation): heiko.Piece
	local label = if extract.phase == "pending" then "Creating run…" else "Create run from changes"
	if extract.can_start then
		return ui.button(
			label,
			nav.workspace_extract({
				kind = "start",
				project = extract.project,
				snapshot_revision = extract.snapshot_revision,
			}),
			"ws-btn-start-new-run"
		)
	end
	return ui.style(ui.text(label), { text = "caption" })
end

local function render_outcome(extract: heiko.WorkspaceExtract, nav: heiko.Navigation): heiko.Piece?
	if extract.phase == "pending" then
		return ui.style(ui.text("Creating run from changes…"), { tone = "info" })
	elseif extract.phase == "created" and extract.created_run ~= nil then
		local title = extract.created_title or extract.created_run
		local detail = if extract.file_count > 0
			then string.format(
				'Created run "%s" with %d %s (no agent turn started).',
				title,
				extract.file_count,
				if extract.file_count == 1 then "file" else "files"
			)
			else string.format('Created run "%s" from your changes (no agent turn started).', title)
		return ui.style(
			ui.row({
				ui.text(detail),
				ui.button(
					"Open run",
					nav.workspace_extract({
						kind = "open_created_run",
						project = extract.project,
						run = extract.created_run,
						request_id = extract.request_id,
					}),
					"ws-extract-open-run"
				),
			}),
			{ spacing = "small" }
		)
	elseif extract.phase == "failed" then
		local message = extract.error or "Unknown error"
		return ui.style(ui.text(string.format("Could not create run: %s", message)), { tone = "bad" })
	end
	return nil
end

local function render(
	extract: heiko.WorkspaceExtract,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local _ = window
	local items: { heiko.Piece } = {}
	local outcome = render_outcome(extract, nav)
	if outcome ~= nil then
		table.insert(items, outcome)
	end
	table.insert(items, render_control(extract, nav))
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	render = render,
	render_control = render_control,
	render_outcome = render_outcome,
})
