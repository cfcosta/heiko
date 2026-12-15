--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local workspace_discard = require("workspace-discard")
local workspace_extract = require("workspace-extract")
local truncate_label = kit.truncate
local chunk_rows = kit.chunk_rows

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render_dependency_prompt(
	project: string,
	snapshot_revision: number,
	dep: any,
	compact: boolean,
	available: number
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
				dispatch({
					kind = "workspace_move_choose_dependency_fork",
					project = project,
					snapshot_revision = snapshot_revision,
					parent_run = dep.first_run_id,
				}),
				"ws-dep-fork"
			),
			{ selected = true }
		),
		ui.button(
			"Move to " .. short_title,
			dispatch({
				kind = "workspace_move_choose_dependency_move",
				project = project,
				snapshot_revision = snapshot_revision,
				target_run = dep.first_run_id,
			}),
			"ws-dep-move"
		),
		ui.style(
			ui.button(
				"Cancel",
				dispatch({
					kind = "workspace_move_dismiss_dependency",
					project = project,
					snapshot_revision = snapshot_revision,
				}),
				"ws-dep-dismiss"
			),
			{ accessible_name = "Dismiss dependency" }
		),
	}
	local per_row = if available < 420 then 1 elseif compact then 2 else math.clamp(math.floor(available / 160), 2, 3)
	for _, line in chunk_rows(actions, per_row, "small") do
		table.insert(items, line)
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_dirty_file(
	project: string,
	snapshot_revision: number,
	file: any,
	multi_repo: boolean,
	compact: boolean
): heiko.Piece
	local display_path = if multi_repo and file.repo ~= "" then (file.repo .. "/" .. file.path) else file.path
	local visible_path = if compact then truncate_label(display_path, 28) else display_path
	local identity = if file.repo ~= "" then (file.repo .. "/" .. file.path) else file.path
	local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
	local select_btn = ui.style(
		ui.button(
			letter .. " " .. visible_path,
			dispatch({
				kind = "workspace_move_select_dirty_file",
				project = project,
				snapshot_revision = snapshot_revision,
				repo = file.repo,
				path = file.path,
			}),
			"ws-dirty-select-" .. identity
		),
		{
			selected = file.selected,
			accessible_name = display_path,
		}
	)
	local stats = ui.style(ui.text(string.format("+%d -%d", file.added, file.removed)), { text = "caption" })
	local open_btn: heiko.Piece? = if file.can_open_editor
		then ui.style(
			ui.button(
				"Open in editor",
				dispatch({
					kind = "workspace_move_open_dirty_in_editor",
					project = project,
					snapshot_revision = snapshot_revision,
					repo = file.repo,
					path = file.path,
				}),
				"ws-dirty-open-" .. identity
			),
			{ accessible_name = "Open " .. display_path .. " in editor" }
		)
		else nil
	if compact then
		local meta_parts: { heiko.Piece } = { stats }
		if open_btn then
			table.insert(meta_parts, open_btn)
		end
		return ui.style(
			ui.stack({ select_btn, ui.style(ui.row(meta_parts), { spacing = "small", align = "center" }) }),
			{ spacing = "none" }
		)
	end
	local parts: { heiko.Piece } = { select_btn, stats }
	if open_btn then
		table.insert(parts, open_btn)
	end
	return ui.style(ui.row(parts), { spacing = "small" })
end

local function render(
	_move: any,
	window: heiko.Window,
	_nav: heiko.Navigation?,
	children: heiko.RootChildren
): heiko.Piece
	local state = (window :: any).state
	local move = if state then state.workspace_move else nil
	if move == nil then
		return ui.stack({})
	end
	local extract_state = if state then state.workspace_extract else nil
	local discard_state = if state then state.workspace_discard else nil

	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0))

	local dirty_file_count: number = move.dirty_file_count
	local saved_count: number = move.user_commits_above_megamerge
	local count_label = if dirty_file_count > 0
		then string.format("%d %s", dirty_file_count, if dirty_file_count == 1 then "file" else "files")
		else string.format("%d saved %s", saved_count, if saved_count == 1 then "change" else "changes")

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

	if type(move.dependency) == "table" then
		table.insert(
			sections,
			render_dependency_prompt(move.project, move.snapshot_revision, move.dependency, compact, available)
		)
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
						dispatch({
							kind = "workspace_move_pick_target_run",
							project = move.project,
							snapshot_revision = move.snapshot_revision,
							run = run.id,
						}),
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

	local move_pending_title = kit.non_empty(move.move_pending_title)
	local target_title = kit.non_empty(move.target_title)
	local target_run = kit.non_empty(move.target_run)
	local move_label = if move_pending_title
		then "Moving to " .. truncate_label(move_pending_title, 18) .. "…"
		elseif target_title then "Move to " .. truncate_label(target_title, 18)
		else "Move to run"
	local start_label = if move.extract_pending then "Creating run…" else "Create run from changes"

	local action_items: { heiko.Piece } = {}
	if move.can_move_to_run and target_run then
		table.insert(
			action_items,
			ui.style(
				ui.button(
					move_label,
					dispatch({
						kind = "workspace_move_to_run",
						project = move.project,
						snapshot_revision = move.snapshot_revision,
						target_run = target_run,
					}),
					"ws-btn-move-to-run"
				),
				{ selected = true }
			)
		)
	else
		table.insert(action_items, ui.style(ui.text(move_label), { text = "caption", tone = "info" }))
	end

	if type(extract_state) == "table" then
		table.insert(action_items, workspace_extract.render_control(extract_state))
	elseif move.can_start_new_run then
		table.insert(
			action_items,
			ui.button(
				start_label,
				dispatch({
					kind = "workspace_move_start_new_run",
					project = move.project,
					snapshot_revision = move.snapshot_revision,
				}),
				"ws-btn-start-new-run"
			)
		)
	else
		table.insert(action_items, ui.style(ui.text(start_label), { text = "caption" }))
	end

	if type(discard_state) ~= "table" then
		if move.can_discard then
			table.insert(
				action_items,
				ui.style(
					ui.button(
						"Discard",
						dispatch({
							kind = "workspace_move_click_discard",
							project = move.project,
							snapshot_revision = move.snapshot_revision,
						}),
						"ws-btn-discard"
					),
					{ tone = "bad" }
				)
			)
		else
			table.insert(action_items, ui.style(ui.text("Discard"), { text = "caption" }))
		end
	end

	local action_per_row = if available < 420 then 1 elseif compact then 2 else 3
	for _, line in chunk_rows(action_items, action_per_row, "small") do
		table.insert(sections, line)
	end

	if type(discard_state) == "table" then
		table.insert(sections, workspace_discard.render(discard_state, window, nil, children))
	elseif move.confirming_discard then
		local prompt = kit.non_empty(move.discard_prompt) or "Discard workspace changes?"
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
									dispatch({
										kind = "workspace_move_confirm_discard",
										project = move.project,
										snapshot_revision = move.snapshot_revision,
									}),
									"ws-btn-confirm-discard"
								),
								{ tone = "bad", accessible_name = "Confirm discard" }
							),
							ui.style(
								ui.button(
									"Cancel",
									dispatch({
										kind = "workspace_move_cancel_discard",
										project = move.project,
										snapshot_revision = move.snapshot_revision,
									}),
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

	if compact and type(move.queued_slip) == "table" then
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
							dispatch({
								kind = "workspace_move_cancel_queued_route",
								project = move.project,
								snapshot_revision = move.snapshot_revision,
							}),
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
			table.insert(file_items, render_dirty_file(move.project, move.snapshot_revision, file, move.multi_repo, compact))
		end
		table.insert(sections, ui.style(ui.stack(file_items), { spacing = "small" }))
	end

	return ui.style(ui.stack(sections), { spacing = "normal" })
end

return table.freeze({ render = render })
