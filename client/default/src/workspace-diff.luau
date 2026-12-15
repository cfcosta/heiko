--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local chunk_rows = kit.chunk_rows
local truncate_label = kit.truncate

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function change_kind_letter(kind: string): string
	if kind == "added" then
		return "A"
	elseif kind == "removed" then
		return "D"
	else
		return "M"
	end
end

local function render_filters(diff: any, compact: boolean, available: number): { heiko.Piece }
	local show_repos = #diff.repo_names > 1
	local show_runs = #diff.runs > 1
	if not show_repos and not show_runs then
		return {}
	end

	local pills: { heiko.Piece } = {}
	local repo_filter = kit.non_empty(diff.repo_filter)
	local run_filter = kit.non_empty(diff.run_filter)

	if show_repos then
		table.insert(
			pills,
			ui.style(
				ui.button(
					"All repos",
					dispatch({
						kind = "workspace_diff_set_repo_filter",
						project = diff.project,
						snapshot_revision = diff.snapshot_revision,
					}),
					"ws-filter-repo-all"
				),
				{ selected = repo_filter == nil, variant = "tab" }
			)
		)
		for _, repo in diff.repo_names do
			table.insert(
				pills,
				ui.style(
					ui.button(
						repo,
						dispatch({
							kind = "workspace_diff_set_repo_filter",
							project = diff.project,
							snapshot_revision = diff.snapshot_revision,
							repo = repo,
						}),
						"ws-filter-repo-" .. repo
					),
					{ selected = repo_filter == repo, variant = "tab" }
				)
			)
		end
	end

	if show_runs then
		table.insert(
			pills,
			ui.style(
				ui.button(
					"All runs",
					dispatch({
						kind = "workspace_diff_set_run_filter",
						project = diff.project,
						snapshot_revision = diff.snapshot_revision,
					}),
					"ws-filter-run-all"
				),
				{ selected = run_filter == nil, variant = "tab" }
			)
		)
		for _, run in diff.runs do
			table.insert(
				pills,
				ui.style(
					ui.button(
						truncate_label(run.title, 18),
						dispatch({
							kind = "workspace_diff_set_run_filter",
							project = diff.project,
							snapshot_revision = diff.snapshot_revision,
							run = run.id,
						}),
						"ws-filter-run-" .. run.id
					),
					{
						selected = run_filter == run.id,
						variant = "tab",
						accessible_name = "Filter by run " .. run.title,
					}
				)
			)
		end
	end

	local per_row = if compact
		then (if available >= 380 then 3 else 2)
		else math.clamp(math.floor(available / 140), 2, 6)
	return chunk_rows(pills, per_row, "small")
end

local function render_empty_state(diff: any, compact: boolean): heiko.Piece
	if not diff.snapshot_loaded then
		return ui.style(ui.text("Loading workspace…"), { text = "caption" })
	end
	if diff.total_file_count > 0 then
		local items: { heiko.Piece } = {
			ui.style(ui.text("No files match the current filter."), { text = "caption" }),
		}
		if kit.non_empty(diff.repo_filter) ~= nil or kit.non_empty(diff.run_filter) ~= nil then
			table.insert(
				items,
				ui.style(
					ui.button(
						"Clear filters",
						dispatch({
							kind = "workspace_diff_clear_filters",
							project = diff.project,
							snapshot_revision = diff.snapshot_revision,
						}),
						"ws-btn-clear-filters"
					),
					{ variant = "secondary" }
				)
			)
		end
		if compact then
			return ui.style(ui.stack(items), { spacing = if compact then "none" else "small" })
		end
		return ui.style(ui.row(items), { spacing = "small" })
	end
	if diff.has_repo_errors then
		return ui.style(
			ui.text("Workspace status is incomplete while a repository failed to refresh."),
			{ text = "caption" }
		)
	end
	if diff.has_omitted_files then
		return ui.style(
			ui.text("No tracked changes from main. Oversized files listed above are excluded."),
			{ text = "caption" }
		)
	end
	return ui.style(ui.text("Matches main."), { text = "caption" })
end

local function render_selected_diff(
	diff: any,
	file: any,
	state: any,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	if type(state) ~= "table" or state.kind == "loading" then
		return ui.style(ui.text("Loading diff…"), { text = "caption", tone = "info" })
	end
	if state.kind == "loaded" then
		local surface = children[state.slot]
		if surface then
			return surface
		end
		return ui.style(ui.text("The selected diff is unavailable."), { text = "caption", tone = "warn" })
	end
	if state.kind == "unavailable" then
		local message = kit.non_empty(state.reason) or "Diff preview is unavailable for this file."
		local parts: { heiko.Piece } = {
			ui.style(ui.text(message), { text = "caption", tone = "warn" }),
			ui.style(
				ui.button(
					"Retry",
					dispatch({
						kind = "workspace_diff_retry_file_diff",
						project = diff.project,
						snapshot_revision = diff.snapshot_revision,
						repo = file.repo,
						path = file.path,
					}),
					"ws-combined-diff-retry"
				),
				{ variant = "secondary" }
			),
		}
		if compact then
			return ui.style(ui.stack(parts), { spacing = "small" })
		end
		return ui.style(ui.row(parts), { spacing = "small" })
	end
	local parts: { heiko.Piece } = {
		ui.style(ui.text("Could not load diff: " .. tostring(state.message or "")), { text = "caption", tone = "bad" }),
		ui.style(
			ui.button(
				"Retry",
				dispatch({
					kind = "workspace_diff_retry_file_diff",
					project = diff.project,
					snapshot_revision = diff.snapshot_revision,
					repo = file.repo,
					path = file.path,
				}),
				"ws-combined-diff-retry"
			),
			{ variant = "secondary" }
		),
	}
	if compact then
		return ui.style(ui.stack(parts), { spacing = "small" })
	end
	return ui.style(ui.row(parts), { spacing = "small" })
end

local function render_file_row(
	diff: any,
	file: any,
	show_repo_prefix: boolean,
	selected_state: any,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local display_path = if show_repo_prefix and file.repo ~= ""
		then string.format("%s/%s", file.repo, file.path)
		else file.path
	local row_key = string.format("ws-combined-file-%s/%s", file.repo, file.path)
	local visible_path = if compact then truncate_label(display_path, 30) else display_path
	local label = string.format(
		"%s %s (+%d -%d)",
		change_kind_letter(file.kind),
		visible_path,
		file.added,
		file.removed
	)

	local file_btn = ui.style(
		ui.button(
			label,
			dispatch({
				kind = "workspace_diff_select_file",
				project = diff.project,
				snapshot_revision = diff.snapshot_revision,
				repo = file.repo,
				path = file.path,
			}),
			row_key
		),
		{
			selected = file.selected,
			variant = "ghost",
			accessible_name = display_path,
		}
	)

	local touched_caption: heiko.Piece? = nil
	if #file.touched_by > 0 then
		local runs: { string } = {}
		for _, title in file.touched_by do
			table.insert(runs, title)
		end
		touched_caption = ui.style(ui.text(table.concat(runs, ", ")), { text = "caption" })
	end

	local row_items: { heiko.Piece } = {}
	if touched_caption and not compact then
		table.insert(
			row_items,
			ui.style(
				ui.row({ file_btn, touched_caption }),
				{ surface = "inset", spacing = "small", justify = "between", align = "center" }
			)
		)
	else
		local card_items: { heiko.Piece } = { file_btn }
		if touched_caption then
			table.insert(card_items, touched_caption)
		end
		table.insert(
			row_items,
			ui.style(ui.stack(card_items), { surface = "inset", spacing = "none" })
		)
	end

	if file.selected then
		if string.find(display_path, "/", 1, true) ~= nil then
			table.insert(row_items, ui.style(ui.text(display_path), { text = "caption" }))
		end
		table.insert(row_items, render_selected_diff(diff, file, selected_state, compact, children))
	end

	return ui.style(ui.stack(row_items), { spacing = if compact then "none" else "small" })
end

local function render(
	_diff: any,
	window: heiko.Window,
	_nav: heiko.Navigation?,
	children: heiko.RootChildren
): heiko.Piece
	local state = (window :: any).state
	local diff = if state then state.workspace_diff else nil
	if diff == nil then
		return ui.stack({})
	end

	local compact = window.viewport.width < 720
	local available = math.max(
		200,
		window.viewport.width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0) - (if compact then 0 else 304)
	)

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Combined changes from main"), { text = "heading" }),
	}
	local count = #diff.files
	if count > 0 then
		local noun = if count == 1 then "file" else "files"
		table.insert(
			header_items,
			ui.style(ui.text(string.format("%d %s", count, noun)), { text = "caption" })
		)
	end

	local items: { heiko.Piece } = {
		ui.style(ui.row(header_items), { spacing = "small", justify = "between", align = "center" }),
	}

	for _, line in render_filters(diff, compact, available) do
		table.insert(items, line)
	end

	if count == 0 then
		table.insert(items, render_empty_state(diff, compact))
		return ui.style(ui.stack(items), { spacing = if compact then "none" else "small" })
	end

	local show_repo_prefix = #diff.repo_names > 1 and kit.non_empty(diff.repo_filter) == nil
	for _, file in diff.files do
		table.insert(
			items,
			render_file_row(
				diff,
				file,
				show_repo_prefix,
				if file.selected then diff.selected_state else nil,
				compact,
				children
			)
		)
	end

	return ui.style(ui.stack(items), { spacing = if compact then "none" else "small" })
end

return table.freeze({ render = render })
