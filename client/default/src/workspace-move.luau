--!strict

local heiko = require("heiko")
local ui = heiko.ui
local workspace_discard = require("workspace-discard")
local workspace_extract = require("workspace-extract")

local function truncate_label(raw: string, max_chars: number): string
	local len = utf8.len(raw)
	if len == nil or len <= max_chars then
		return raw
	end
	local cutoff = utf8.offset(raw, math.max(1, max_chars))
	if cutoff == nil then
		return raw
	end
	return string.sub(raw, 1, cutoff - 1) .. "…"
end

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

local function render_dependency_prompt(
	dep: heiko.WorkspaceMoveDependencyPrompt,
	compact: boolean,
	available: number,
	nav: heiko.Navigation
): heiko.Piece
	local titles: { string } = {}
	for _, title in dep.blocking_runs do
		table.insert(titles, title)
	end
	local short_title = truncate_label(dep.first_run_title, 20)
	local items: { heiko.Piece } = {
		ui.style(ui.text("Depends on changes in " .. table.concat(titles, ", ")), { tone = "info" }),
	}
	if #dep.paths > 0 then
		local paths: { string } = {}
		for _, path in dep.paths do
			table.insert(paths, path)
		end
		table.insert(items, ui.style(ui.text(table.concat(paths, ", ")), { text = "caption" }))
	end

	local actions: { heiko.Piece } = {
		ui.style(
			ui.button(
				"Fork from " .. short_title,
				nav.workspace_move({ kind = "choose_dependency_fork", parent_run = dep.first_run_id }),
				"ws-dep-fork"
			),
			{ selected = true }
		),
		ui.button(
			"Move to " .. short_title,
			nav.workspace_move({ kind = "choose_dependency_move", target_run = dep.first_run_id }),
			"ws-dep-move"
		),
		ui.style(
			ui.button("Cancel", nav.workspace_move({ kind = "dismiss_dependency" }), "ws-dep-dismiss"),
			{ accessible_name = "Dismiss dependency" }
		),
	}
	local per_row = if compact then 2 else math.clamp(math.floor(available / 160), 2, 3)
	for _, line in chunk_rows(actions, per_row, "small") do
		table.insert(items, line)
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_dirty_file(
	file: heiko.WorkspaceMoveDirtyFile,
	multi_repo: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local display_path = if multi_repo and file.repo ~= "" then (file.repo .. "/" .. file.path) else file.path
	local identity = if file.repo ~= "" then (file.repo .. "/" .. file.path) else file.path
	local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
	local parts: { heiko.Piece } = {
		ui.style(
			ui.button(
				letter .. " " .. display_path,
				nav.workspace_move({ kind = "select_dirty_file", repo = file.repo, path = file.path }),
				"ws-dirty-select-" .. identity
			),
			{
				selected = file.selected,
				accessible_name = display_path,
			}
		),
		ui.style(ui.text(string.format("+%d -%d", file.added, file.removed)), { text = "caption" }),
	}
	if file.can_open_editor then
		table.insert(
			parts,
			ui.style(
				ui.button(
					"Open in editor",
					nav.workspace_move({ kind = "open_dirty_in_editor", repo = file.repo, path = file.path }),
					"ws-dirty-open-" .. identity
				),
				{ accessible_name = "Open " .. display_path .. " in editor" }
			)
		)
	end
	return ui.style(ui.row(parts), { spacing = "small" })
end

local function render(
	move: heiko.WorkspaceMove,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if window.sidebar then 244 else 0))

	local count_label = if move.dirty_file_count > 0
		then string.format("%d %s", move.dirty_file_count, if move.dirty_file_count == 1 then "file" else "files")
		else string.format(
			"%d saved %s",
			move.user_commits_above_megamerge,
			if move.user_commits_above_megamerge == 1 then "change" else "changes"
		)

	local header_parts: { heiko.Piece } = {
		ui.style(ui.text("Your changes"), { text = "heading" }),
		ui.style(ui.text(count_label), { text = "caption" }),
	}
	if move.dirty_added > 0 or move.dirty_removed > 0 then
		table.insert(
			header_parts,
			ui.style(ui.text(string.format("+%d -%d", move.dirty_added, move.dirty_removed)), { text = "caption" })
		)
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small" }),
	}

	if move.dependency then
		table.insert(sections, render_dependency_prompt(move.dependency, compact, available, nav))
	end

	local title_input = children["native/workspace-commit-title"]
	if title_input then
		table.insert(sections, title_input)
	end

	if #move.target_runs > 0 then
		local picker_items: { heiko.Piece } = {
			ui.style(ui.text("Target run"), { text = "caption" }),
		}
		for _, run in move.target_runs do
			table.insert(
				picker_items,
				ui.style(
					ui.button(
						truncate_label(run.title, 22),
						nav.workspace_move({ kind = "pick_target_run", run = run.id }),
						"ws-pick-target-" .. run.id
					),
					{
						selected = run.selected,
						accessible_name = "Target " .. run.title,
					}
				)
			)
		end
		local picker_per_row = if compact then 2 else math.clamp(math.floor(available / 140), 2, 5)
		for _, line in chunk_rows(picker_items, picker_per_row, "small") do
			table.insert(sections, line)
		end
	end

	local move_label = if move.move_pending_title
		then "Moving to " .. truncate_label(move.move_pending_title, 18) .. "…"
		elseif move.target_title then "Move to " .. truncate_label(move.target_title, 18)
		else "Move to run"
	local start_label = if move.extract_pending then "Creating run…" else "Create run from changes"

	local action_items: { heiko.Piece } = {}
	if move.can_move_to_run and move.target_run then
		table.insert(
			action_items,
			ui.style(
				ui.button(
					move_label,
					nav.workspace_move({ kind = "move_to_run", target_run = move.target_run }),
					"ws-btn-move-to-run"
				),
				{ selected = true }
			)
		)
	else
		table.insert(action_items, ui.style(ui.text(move_label), { text = "caption", tone = "info" }))
	end

	if window.workspace_extract then
		table.insert(action_items, workspace_extract.render_control(window.workspace_extract, nav))
	elseif move.can_start_new_run then
		table.insert(
			action_items,
			ui.button(start_label, nav.workspace_move({ kind = "start_new_run" }), "ws-btn-start-new-run")
		)
	else
		table.insert(action_items, ui.style(ui.text(start_label), { text = "caption" }))
	end

	if window.workspace_discard == nil then
		if move.can_discard then
			table.insert(
				action_items,
				ui.style(
					ui.button("Discard", nav.workspace_move({ kind = "click_discard" }), "ws-btn-discard"),
					{ tone = "bad" }
				)
			)
		else
			table.insert(action_items, ui.style(ui.text("Discard"), { text = "caption" }))
		end
	end

	local action_per_row = if compact then 2 else 3
	for _, line in chunk_rows(action_items, action_per_row, "small") do
		table.insert(sections, line)
	end

	if window.workspace_discard then
		table.insert(sections, workspace_discard.render(window.workspace_discard, window, nav, children))
	elseif move.confirming_discard then
		local prompt = move.discard_prompt or "Discard workspace changes?"
		table.insert(
			sections,
			ui.style(
				ui.stack({
					ui.style(ui.text(prompt), { tone = "bad" }),
					ui.style(
						ui.row({
							ui.style(
								ui.button(
									"Discard",
									nav.workspace_move({ kind = "confirm_discard" }),
									"ws-btn-confirm-discard"
								),
								{ tone = "bad", accessible_name = "Confirm discard" }
							),
							ui.style(
								ui.button(
									"Cancel",
									nav.workspace_move({ kind = "cancel_discard" }),
									"ws-btn-cancel-discard"
								),
								{ accessible_name = "Cancel discard" }
							),
						}),
						{ spacing = "small" }
					),
				}),
				{ spacing = "small" }
			)
		)
	end

	if compact and move.queued_slip then
		table.insert(
			sections,
			ui.style(
				ui.row({
					ui.style(
						ui.text(string.format("Moves to %s after this turn", move.queued_slip.target_title)),
						{ text = "caption", tone = "info" }
					),
					ui.style(
						ui.button(
							"Cancel",
							nav.workspace_move({ kind = "cancel_queued_route" }),
							"ws-routing-cancel-queued"
						),
						{ accessible_name = "Cancel queued move" }
					),
				}),
				{ spacing = "small" }
			)
		)
	end

	if #move.dirty_files > 0 then
		local file_items: { heiko.Piece } = {}
		for _, file in move.dirty_files do
			table.insert(file_items, render_dirty_file(file, move.multi_repo, nav))
		end
		table.insert(sections, ui.style(ui.stack(file_items), { spacing = "small" }))
	end

	return ui.style(ui.stack(sections), { spacing = "normal" })
end

return table.freeze({ render = render })
