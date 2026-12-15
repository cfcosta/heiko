--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render_control(extract: any, _nav: heiko.Navigation?): heiko.Piece
	local label = if extract.phase == "pending" then "Creating run…" else "Create run from changes"
	if extract.can_start then
		return ui.button(
			label,
			dispatch({
				kind = "workspace_extract_start",
				project = extract.project,
				snapshot_revision = extract.snapshot_revision,
			}),
			"ws-btn-start-new-run"
		)
	end
	return ui.style(ui.text(label), { text = "caption" })
end

local function render_outcome(extract: any, _nav: heiko.Navigation?): heiko.Piece?
	if extract.phase == "pending" then
		return ui.style(ui.text("Creating run from changes…"), { tone = "info" })
	elseif extract.phase == "created" and kit.non_empty(extract.created_run) ~= nil then
		local created_run = extract.created_run :: string
		local title: string = kit.non_empty(extract.created_title) or created_run
		local file_count: number = extract.file_count
		local detail = if file_count > 0
			then string.format(
				'Created run "%s" with %d %s (no agent turn started).',
				title,
				file_count,
				if file_count == 1 then "file" else "files"
			)
			else string.format('Created run "%s" from your changes (no agent turn started).', title)
		return ui.style(
			ui.row({
				ui.text(detail),
				ui.button(
					"Open run",
					dispatch({
						kind = "workspace_extract_open_created_run",
						project = extract.project,
						run = created_run,
					}),
					"ws-extract-open-run"
				),
			}),
			{ spacing = "small" }
		)
	elseif extract.phase == "failed" then
		local message = kit.non_empty(extract.error) or "Unknown error"
		return ui.style(ui.text(string.format("Could not create run: %s", message)), { tone = "bad" })
	end
	return nil
end

local function render(_extract: any, window: heiko.Window, _nav: heiko.Navigation?): heiko.Piece
	local state = (window :: any).state
	local extract = if state then state.workspace_extract else nil
	if extract == nil then
		return ui.stack({})
	end
	local items: { heiko.Piece } = {}
	local outcome = render_outcome(extract)
	if outcome ~= nil then
		table.insert(items, outcome)
	end
	table.insert(items, render_control(extract))
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	render = render,
	render_control = render_control,
	render_outcome = render_outcome,
})
