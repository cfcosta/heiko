--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function chunk_rows(items: { heiko.Piece }, per_row: number, spacing: ("small" | "normal")?): { heiko.Piece }
	local rows: { heiko.Piece } = {}
	local line: { heiko.Piece } = {}
	local limit = math.max(1, per_row)
	for _, item in items do
		table.insert(line, item)
		if #line == limit then
			table.insert(rows, ui.style(ui.row(line), { spacing = spacing or "small" }))
			line = {}
		end
	end
	if #line > 0 then
		table.insert(rows, ui.style(ui.row(line), { spacing = spacing or "small" }))
	end
	return rows
end

local function truncate_label(raw: string, max_chars: number): string
	if utf8.len(raw) == nil or #raw <= max_chars then
		return raw
	end
	local count = utf8.len(raw) or #raw
	if count <= max_chars then
		return raw
	end
	local cutoff = utf8.offset(raw, math.max(1, max_chars))
	if cutoff == nil then
		return raw
	end
	return string.sub(raw, 1, cutoff - 1) .. "…"
end

local function change_kind_letter(kind: heiko.WorkspaceDiffChangeKind): string
	if kind == "added" then
		return "A"
	elseif kind == "removed" then
		return "D"
	else
		return "M"
	end
end

local function render_filters(
	diff: heiko.WorkspaceDiff,
	compact: boolean,
	available: number,
	nav: heiko.Navigation
): { heiko.Piece }
	local show_repos = #diff.repo_names > 1
	local show_runs = #diff.runs > 1
	if not show_repos and not show_runs then
		return {}
	end

	local pills: { heiko.Piece } = {}

	if show_repos then
		table.insert(
			pills,
			ui.style(
				ui.button(
					"All repos",
					nav.workspace_diff({ kind = "set_repo_filter" }),
					"ws-filter-repo-all"
				),
				{ selected = diff.repo_filter == nil, variant = "tab" }
			)
		)
		for _, repo in diff.repo_names do
			table.insert(
				pills,
				ui.style(
					ui.button(
						repo,
						nav.workspace_diff({ kind = "set_repo_filter", repo = repo }),
						"ws-filter-repo-" .. repo
					),
					{ selected = diff.repo_filter == repo, variant = "tab" }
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
					nav.workspace_diff({ kind = "set_run_filter" }),
					"ws-filter-run-all"
				),
				{ selected = diff.run_filter == nil, variant = "tab" }
			)
		)
		for _, run in diff.runs do
			table.insert(
				pills,
				ui.style(
					ui.button(
						truncate_label(run.title, 18),
						nav.workspace_diff({ kind = "set_run_filter", run = run.id }),
						"ws-filter-run-" .. run.id
					),
					{
						selected = diff.run_filter == run.id,
						variant = "tab",
						accessible_name = "Filter by run " .. run.title,
					}
				)
			)
		end
	end

	local per_row = if compact then 2 else math.clamp(math.floor(available / 140), 2, 6)
	return chunk_rows(pills, per_row, "small")
end

local function render_empty_state(
	diff: heiko.WorkspaceDiff,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	if not diff.snapshot_loaded then
		return ui.style(ui.text("Loading workspace…"), { text = "caption" })
	end
	if diff.total_file_count > 0 then
		local items: { heiko.Piece } = {
			ui.style(ui.text("No files match the current filter."), { text = "caption" }),
		}
		if diff.repo_filter ~= nil or diff.run_filter ~= nil then
			table.insert(
				items,
				ui.style(
					ui.button("Clear filters", nav.workspace_diff({ kind = "clear_filters" }), "ws-btn-clear-filters"),
					{ variant = "secondary" }
				)
			)
		end
		if compact then
			return ui.style(ui.stack(items), { spacing = "small" })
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
	file: heiko.WorkspaceDiffFileRow,
	state: heiko.WorkspaceDiffState?,
	compact: boolean,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	if state == nil or state.kind == "loading" then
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
		local message = if state.reason and state.reason ~= ""
			then state.reason
			else "Diff preview is unavailable for this file."
		local parts: { heiko.Piece } = {
			ui.style(ui.text(message), { text = "caption", tone = "warn" }),
			ui.style(
				ui.button(
					"Retry",
					nav.workspace_diff({ kind = "retry_file_diff", repo = file.repo, path = file.path }),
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
		ui.style(ui.text("Could not load diff: " .. state.message), { text = "caption", tone = "bad" }),
		ui.style(
			ui.button(
				"Retry",
				nav.workspace_diff({ kind = "retry_file_diff", repo = file.repo, path = file.path }),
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
	file: heiko.WorkspaceDiffFileRow,
	show_repo_prefix: boolean,
	selected_state: heiko.WorkspaceDiffState?,
	compact: boolean,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local display_path = if show_repo_prefix and file.repo ~= ""
		then string.format("%s/%s", file.repo, file.path)
		else file.path
	local row_key = string.format("ws-combined-file-%s/%s", file.repo, file.path)
	local label = string.format(
		"%s %s (+%d -%d)",
		change_kind_letter(file.kind),
		display_path,
		file.added,
		file.removed
	)

	local file_btn = ui.style(
		ui.button(
			label,
			nav.workspace_diff({ kind = "select_file", repo = file.repo, path = file.path }),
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
		table.insert(
			row_items,
			ui.style(ui.row({ file_btn }), { surface = "inset", spacing = "small", align = "center" })
		)
		if touched_caption then
			table.insert(row_items, touched_caption)
		end
	end

	if file.selected then
		if string.find(display_path, "/", 1, true) ~= nil then
			table.insert(row_items, ui.style(ui.text(display_path), { text = "caption" }))
		end
		table.insert(row_items, render_selected_diff(file, selected_state, compact, nav, children))
	end

	return ui.style(ui.stack(row_items), { spacing = "small" })
end

local function render(
	diff: heiko.WorkspaceDiff,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(
		200,
		window.viewport.width - (if window.sidebar then 244 else 0) - (if compact then 0 else 304)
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

	for _, line in render_filters(diff, compact, available, nav) do
		table.insert(items, line)
	end

	if count == 0 then
		table.insert(items, render_empty_state(diff, compact, nav))
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	local show_repo_prefix = #diff.repo_names > 1 and diff.repo_filter == nil
	for _, file in diff.files do
		table.insert(
			items,
			render_file_row(
				file,
				show_repo_prefix,
				if file.selected then diff.selected_state else nil,
				compact,
				nav,
				children
			)
		)
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({ render = render })
