--!strict

local heiko = require("heiko")
local ui = heiko.ui
local workspace_conflicts = require("workspace-conflicts")
local workspace_diff = require("workspace-diff")
local workspace_extract = require("workspace-extract")
local workspace_move = require("workspace-move")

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

local function format_byte_size(bytes: number): string
	local mib = 1024 * 1024
	local kib = 1024
	if bytes >= mib then
		return string.format("%.1f MiB", bytes / mib)
	elseif bytes >= kib then
		return string.format("%.1f KiB", bytes / kib)
	else
		return string.format("%d B", bytes)
	end
end

local function render_header(
	rail: heiko.WorkspaceRail,
	compact: boolean,
	available: number,
	nav: heiko.Navigation
): heiko.Piece
	local title_items: { heiko.Piece } = {
		ui.style(ui.text("Workspace"), { text = "heading" }),
	}

	if #rail.repo_names > 0 then
		local parts: { string } = {}
		for _, repo in rail.repo_names do
			table.insert(parts, repo)
		end
		if not rail.origin_sync.up_to_date or rail.origin_sync.behind_commits > 0 then
			if rail.origin_sync.behind_commits > 0 then
				table.insert(parts, string.format("%d behind main", rail.origin_sync.behind_commits))
			else
				table.insert(parts, "updates on main")
			end
		end
		table.insert(title_items, ui.style(ui.text(table.concat(parts, " · ")), { text = "caption" }))
	end

	local title_block = ui.style(ui.stack(title_items), { spacing = "none" })
	local items: { heiko.Piece } = {}

	if rail.surface ~= "empty_no_repos" and rail.snapshot_loaded then
		local actions: { heiko.Piece } = {
			ui.style(
				ui.button("Update from main", nav.workspace_rail({ kind = "update_from_main" }), "ws-btn-update-main"),
				{ variant = "secondary" }
			),
		}

		if rail.can_open_editor and rail.surface ~= "conflicts" then
			local editor_label = if rail.surface == "your_changes"
				then "Open project in editor"
				else "Open in editor"
			table.insert(
				actions,
				ui.style(
					ui.button(editor_label, nav.workspace_rail({ kind = "open_editor" }), "ws-btn-open-editor"),
					{ variant = "ghost" }
				)
			)
		end

		if rail.primary_action == "resolve_conflicts" then
			if rail.resolving_with_agent then
				table.insert(
					actions,
					ui.style(ui.text("Resolving with agent…"), { text = "caption", tone = "info" })
				)
			else
				table.insert(
					actions,
					ui.style(
						ui.button(
							"Resolve with agent",
							nav.workspace_rail({ kind = "resolve_with_agent" }),
							"ws-primary-resolve"
						),
						{ selected = true, variant = "primary" }
					)
				)
			end
		elseif rail.primary_action == "move_to_run" then
			if rail.can_open_terminal then
				table.insert(
					actions,
					ui.style(
						ui.button("Open terminal", nav.workspace_rail({ kind = "open_terminal" }), "ws-header-terminal"),
						{ variant = "secondary" }
					)
				)
			end
		elseif rail.primary_action == "open_terminal" then
			if rail.can_open_terminal then
				table.insert(
					actions,
					ui.style(
						ui.button(
							"Open terminal",
							nav.workspace_rail({ kind = "open_terminal" }),
							"ws-primary-terminal"
						),
						{ selected = true, variant = "primary" }
					)
				)
			end
		end

		if not compact and available >= 640 then
			local actions_row = ui.style(ui.row(actions), { spacing = "small", align = "center" })
			table.insert(
				items,
				ui.style(ui.row({ title_block, actions_row }), { spacing = "normal", justify = "between", align = "center" })
			)
		else
			table.insert(items, title_block)
			local per_row = if compact then 2 else math.clamp(math.floor(available / 160), 2, 4)
			for _, line in chunk_rows(actions, per_row, "small") do
				table.insert(items, line)
			end
		end
	else
		table.insert(items, title_block)
	end

	if rail.can_open_terminal and rail.terminal_picker_open and #rail.repo_names > 1 then
		local picker_items: { heiko.Piece } = {
			ui.style(ui.text("Open terminal in"), { text = "caption" }),
		}
		for _, repo in rail.repo_names do
			table.insert(
				picker_items,
				ui.style(
					ui.button(
						repo,
						nav.workspace_rail({ kind = "launch_terminal", repo = repo }),
						"ws-terminal-repo-" .. repo
					),
					{ variant = "secondary" }
				)
			)
		end
		table.insert(
			picker_items,
			ui.style(
				ui.button("Workspace root", nav.workspace_rail({ kind = "launch_terminal" }), "ws-terminal-root"),
				{ variant = "secondary" }
			)
		)
		table.insert(
			picker_items,
			ui.style(
				ui.button("Cancel", nav.workspace_rail({ kind = "close_terminal_picker" }), "ws-terminal-cancel"),
				{ variant = "ghost" }
			)
		)
		local picker_per_row = math.clamp(math.floor(available / 130), 2, 6)
		local picker_rows = chunk_rows(picker_items, picker_per_row, "small")
		table.insert(items, ui.style(ui.stack(picker_rows), { surface = "inset", spacing = "small" }))
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_banners(
	rail: heiko.WorkspaceRail,
	window: heiko.Window,
	nav: heiko.Navigation
): { heiko.Piece }
	local banners: { heiko.Piece } = {}

	if rail.last_notice and rail.last_notice ~= "" then
		table.insert(banners, ui.style(ui.text(rail.last_notice), { tone = "info" }))
	end

	if #rail.repo_errors > 0 then
		local err_items: { heiko.Piece } = {
			ui.style(
				ui.row({
					ui.style(ui.text("Some repositories could not be refreshed"), { tone = "bad" }),
					ui.style(
						ui.button("Retry", nav.workspace_rail({ kind = "retry_refresh" }), "ws-btn-retry-refresh"),
						{ variant = "secondary" }
					),
				}),
				{ spacing = "small", justify = "between", align = "center" }
			),
		}
		for _, err in rail.repo_errors do
			table.insert(
				err_items,
				ui.style(ui.text(string.format("%s: %s", err.repo, err.message)), { text = "caption" })
			)
		end
		table.insert(banners, ui.style(ui.stack(err_items), { surface = "card", spacing = "small" }))
	end

	if #rail.omitted_large_files > 0 then
		local count = #rail.omitted_large_files
		local noun = if count == 1 then "file" else "files"
		local explanation = if rail.has_dirty
			then "Excluded from Workspace actions because they exceed the size limit. Moving or creating a run will only include the tracked changes below."
			else "Excluded from Workspace actions because they exceed the size limit."
		local omitted_items: { heiko.Piece } = {
			ui.style(ui.text(string.format("%d oversized %s excluded", count, noun)), { tone = "warn" }),
			ui.style(ui.text(explanation), { text = "caption" }),
		}
		for _, file in rail.omitted_large_files do
			local label = if file.repo == "" then file.path else string.format("%s/%s", file.repo, file.path)
			table.insert(
				omitted_items,
				ui.style(
					ui.text(
						string.format(
							"%s (%s > %s limit)",
							label,
							format_byte_size(file.size),
							format_byte_size(file.max_size)
						)
					),
					{ text = "caption" }
				)
			)
		end
		table.insert(banners, ui.style(ui.stack(omitted_items), { spacing = "none" }))
	end

	local feedback = rail.move_feedback
	if feedback then
		if feedback.kind == "pending" then
			table.insert(
				banners,
				ui.style(ui.text(string.format("Moving changes to %s…", feedback.target_title)), { tone = "info" })
			)
		elseif feedback.kind == "queued" then
			local noun = if feedback.file_count == 1 then "file" else "files"
			table.insert(
				banners,
				ui.style(
					ui.text(
						string.format(
							"Scheduled to move %d %s to %s after this turn.",
							feedback.file_count,
							noun,
							feedback.target_title
						)
					),
					{ tone = "info" }
				)
			)
		elseif feedback.kind == "applied" then
			table.insert(
				banners,
				ui.style(
					ui.row({
						ui.text(string.format("Moved changes to %s.", feedback.target_title)),
						ui.style(
							ui.button(
								"Open run",
								nav.workspace_rail({ kind = "open_run", run = feedback.target_run }),
								"ws-move-open-run"
							),
							{ variant = "secondary" }
						),
					}),
					{ surface = "inset", spacing = "small", justify = "between", align = "center" }
				)
			)
		elseif feedback.kind == "failed" then
			table.insert(
				banners,
				ui.style(
					ui.text(string.format("Could not move changes to %s: %s", feedback.target_title, feedback.message)),
					{ tone = "bad" }
				)
			)
		end
	end

	if window.workspace_extract then
		local extract_outcome = workspace_extract.render_outcome(window.workspace_extract, nav)
		if extract_outcome then
			table.insert(banners, extract_outcome)
		end
	else
		local outcome = rail.extract_outcome
		if outcome then
			if outcome.kind == "pending" then
				table.insert(banners, ui.style(ui.text("Creating run from changes…"), { tone = "info" }))
			elseif outcome.kind == "created" then
				local detail = if outcome.file_count > 0
					then string.format(
						'Created run "%s" with %d %s (no agent turn started).',
						outcome.title,
						outcome.file_count,
						if outcome.file_count == 1 then "file" else "files"
					)
					else string.format('Created run "%s" from your changes (no agent turn started).', outcome.title)
				table.insert(
					banners,
					ui.style(
						ui.row({
							ui.text(detail),
							ui.style(
								ui.button(
									"Open run",
									nav.workspace_rail({ kind = "open_run", run = outcome.run }),
									"ws-extract-open-run"
								),
								{ variant = "secondary" }
							),
						}),
						{ surface = "inset", spacing = "small", justify = "between", align = "center" }
					)
				)
			elseif outcome.kind == "failed" then
				table.insert(
					banners,
					ui.style(ui.text(string.format("Could not create run: %s", outcome.message)), { tone = "bad" })
				)
			end
		end
	end

	return banners
end

local function render_run_row(
	row: heiko.WorkspaceRailRunRow,
	multi_repo: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local included = not row.excluded
	local toggle_label = if included then "Exclude" else "Include"
	local toggle = ui.style(
		ui.button(
			if included then "✓" else "○",
			nav.workspace_rail({ kind = "toggle_exclude", run = row.id }),
			"ws-toggle-run-" .. row.id
		),
		{
			selected = included,
			variant = "ghost",
			accessible_name = string.format("%s %s", toggle_label, row.title),
		}
	)
	local open_btn = ui.style(
		ui.button(row.title, nav.workspace_rail({ kind = "open_run", run = row.id }), "ws-open-run-" .. row.id),
		{ variant = "ghost", accessible_name = row.title }
	)

	local standing = if not included
		then "excluded"
		elseif row.conflicted then "conflicted"
		elseif row.running then "working"
		elseif row.status == "in_review" then "in review"
		else "in progress"
	local standing_tone: "neutral" | "good" | "warn" | "bad" | "info" = if not included
		then "neutral"
		elseif row.conflicted then "bad"
		elseif row.running then "good"
		elseif row.status == "in_review" then "info"
		else "neutral"

	local meta_parts: { string } = { standing }
	if row.optimistic_pending then
		table.insert(meta_parts, "updating…")
	end
	if multi_repo and #row.touched_repos > 0 then
		local repos: { string } = {}
		for _, repo in row.touched_repos do
			table.insert(repos, repo)
		end
		table.insert(meta_parts, table.concat(repos, ", "))
	end
	if included and #row.main_conflict_paths > 0 then
		table.insert(meta_parts, "conflicts with main")
	elseif included and row.needs_rebase then
		table.insert(meta_parts, "behind main")
	end

	local row_items: { heiko.Piece } = {
		ui.style(ui.row({ toggle, open_btn }), { spacing = "small" }),
		ui.style(ui.text(table.concat(meta_parts, " · ")), { text = "caption", tone = standing_tone }),
	}

	if included and #row.main_conflict_paths > 0 then
		table.insert(
			row_items,
			ui.style(
				ui.button(
					"Update & resolve",
					nav.workspace_rail({ kind = "rebase_run", run = row.id }),
					"ws-rebase-run-" .. row.id
				),
				{ variant = "secondary" }
			)
		)
	end

	if row.queued_route then
		local noun = if row.queued_route.file_count == 1 then "file" else "files"
		table.insert(
			row_items,
			ui.style(
				ui.row({
					ui.style(
						ui.text(string.format("moving %d %s after turn", row.queued_route.file_count, noun)),
						{ text = "caption", tone = "info" }
					),
					ui.style(
						ui.button("Cancel", nav.workspace_rail({ kind = "cancel_queued_route" }), "ws-cancel-queued"),
						{ variant = "ghost" }
					),
				}),
				{ spacing = "small", justify = "between", align = "center" }
			)
		)
	end

	return ui.style(ui.stack(row_items), { surface = "inset", spacing = "none" })
end

local function render_rail(
	rail: heiko.WorkspaceRail,
	show_your_changes_summary: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local items: { heiko.Piece } = {}

	if show_your_changes_summary then
		local receipt = if not rail.snapshot_loaded
			then "loading…"
			elseif rail.has_dirty then (if rail.dirty_added > 0 or rail.dirty_removed > 0
				then string.format("+%d -%d", rail.dirty_added, rail.dirty_removed)
				else string.format("%d saved", rail.user_commits_above_megamerge))
			elseif #rail.repo_errors > 0 then "incomplete"
			elseif #rail.omitted_large_files > 0 then "excluded files"
			else "clean"
		local receipt_tone: "neutral" | "good" | "warn" | "bad" | "info" = if not rail.snapshot_loaded
			then "neutral"
			elseif rail.has_dirty then "info"
			elseif #rail.repo_errors > 0 then "bad"
			elseif #rail.omitted_large_files > 0 then "warn"
			else "neutral"

		table.insert(
			items,
			ui.style(
				ui.row({
					ui.text("Your changes"),
					ui.style(ui.text(receipt), { text = "caption", tone = receipt_tone }),
				}),
				{ surface = "inset", spacing = "small", justify = "between", align = "center" }
			)
		)
	end

	local head_items: { heiko.Piece } = {
		ui.style(ui.text("Runs in workspace"), { text = "caption" }),
	}
	if rail.included_run_count < #rail.runs then
		table.insert(
			head_items,
			ui.style(
				ui.text(string.format("%d of %d", rail.included_run_count, #rail.runs)),
				{ text = "caption" }
			)
		)
	end
	table.insert(items, ui.style(ui.row(head_items), { spacing = "small", justify = "between", align = "center" }))

	if #rail.runs == 0 then
		table.insert(items, ui.style(ui.text("No active runs."), { text = "caption" }))
	else
		local multi_repo = #rail.repo_names > 1
		for _, row in rail.runs do
			table.insert(items, render_run_row(row, multi_repo, nav))
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_main_anchor(sync: heiko.WorkspaceRailOriginSync): heiko.Piece
	local parts: { heiko.Piece } = {
		ui.style(ui.text("main"), { text = "caption" }),
	}
	if not sync.up_to_date or sync.behind_commits > 0 then
		local label = if sync.behind_commits > 0
			then string.format("%d behind", sync.behind_commits)
			else "updates ready"
		table.insert(parts, ui.style(ui.text(label), { text = "caption", tone = "info" }))
	end
	return ui.style(ui.row(parts), { surface = "inset", spacing = "small", justify = "between", align = "center" })
end

local function render(
	rail: heiko.WorkspaceRail,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if window.sidebar then 244 else 0))
	local header = render_header(rail, compact, available, nav)

	if rail.surface == "empty_no_repos" then
		local empty_items: { heiko.Piece } = {}
		if rail.last_notice and rail.last_notice ~= "" then
			table.insert(empty_items, ui.style(ui.text(rail.last_notice), { tone = "info" }))
		end
		table.insert(empty_items, ui.text("No repositories in this project yet."))
		table.insert(
			empty_items,
			ui.style(
				ui.button(
					"Add repositories",
					nav.workspace_rail({ kind = "add_repositories" }),
					"ws-empty-add-repos"
				),
				{ selected = true, variant = "primary" }
			)
		)
		return ui.with_header(header, ui.style(ui.stack(empty_items), { spacing = "normal" }))
	end

	local banners = render_banners(rail, window, nav)
	local surface: heiko.Piece? = nil
	if rail.surface == "combined_diff" and window.workspace_diff then
		surface = workspace_diff.render(window.workspace_diff, window, nav, children)
	elseif rail.surface == "conflicts" and window.workspace_conflicts then
		surface = workspace_conflicts.render(window.workspace_conflicts, window, nav)
	elseif rail.surface == "your_changes" and window.workspace_move then
		surface = workspace_move.render(window.workspace_move, window, nav, children)
	elseif rail.has_surface then
		surface = children["native/workspace-surface"]
	end
	local main_anchor = render_main_anchor(rail.origin_sync)

	if compact then
		local sections: { heiko.Piece } = {}
		for _, banner in banners do
			table.insert(sections, banner)
		end
		if rail.surface == "conflicts" then
			if surface then
				table.insert(sections, surface)
			end
			table.insert(sections, render_rail(rail, true, nav))
			table.insert(sections, main_anchor)
		elseif rail.surface == "your_changes" then
			if surface then
				table.insert(sections, surface)
			end
			table.insert(sections, render_rail(rail, false, nav))
			table.insert(sections, main_anchor)
		else
			table.insert(sections, render_rail(rail, true, nav))
			table.insert(sections, main_anchor)
			if surface then
				table.insert(sections, surface)
			end
		end
		return ui.with_header(header, ui.style(ui.stack(sections), { spacing = "normal" }))
	end

	local rail_width = if available >= 1000 then 304 else 252
	local left_column = ui.with_footer(main_anchor, render_rail(rail, true, nav))
	local right_items: { heiko.Piece } = {}
	for _, banner in banners do
		table.insert(right_items, banner)
	end
	if surface then
		table.insert(right_items, surface)
	end
	local right_column = ui.style(ui.stack(right_items), { spacing = "normal" })
	return ui.with_header(header, ui.split(left_column, right_column, rail_width))
end

return table.freeze({ render = render })
