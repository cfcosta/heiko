--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local chunk_rows = kit.chunk_rows
local truncate_label = kit.truncate

local function conflict_key(repo: string, path: string): string
	return repo .. ":" .. path
end

local function render_conflict_block(
	project: string,
	snapshot_revision: number,
	item: any,
	multi_repo: boolean,
	compact: boolean,
	available: number
): heiko.Piece
	local key_suffix = conflict_key(item.repo, item.path)
	local display_path = if multi_repo and item.repo ~= "" then item.repo .. "/" .. item.path else item.path
	local pair_label = "main"
	if #item.colliding_runs > 0 then
		local run_names: { string } = {}
		for _, run_name in item.colliding_runs do
			table.insert(run_names, run_name)
		end
		pair_label = table.concat(run_names, " × ")
	end

	local block_items: { heiko.Piece } = {
		ui.style(ui.text(pair_label), { tone = "bad" }),
		ui.style(ui.text(display_path), { text = "body" }),
	}

	local meta_items: { heiko.Piece } = {}
	if item.added > 0 or item.removed > 0 then
		table.insert(
			meta_items,
			ui.style(ui.text(string.format("+%d -%d", item.added, item.removed)), { text = "caption" })
		)
	end

	if item.resolution_state == "ready_to_apply" then
		table.insert(
			meta_items,
			ui.button(
				"Apply resolution",
				kit.dispatch({
					kind = "workspace_conflicts_apply_manual_resolution",
					project = project,
					snapshot_revision = snapshot_revision,
					repo = item.repo,
					path = item.path,
					choice = "working_copy",
				}),
				"ws-conflict-apply-" .. key_suffix
			)
		)
	elseif item.resolution_state == "markerless_needs_choice" then
		table.insert(
			meta_items,
			ui.button(
				"Keep file",
				kit.dispatch({
					kind = "workspace_conflicts_apply_manual_resolution",
					project = project,
					snapshot_revision = snapshot_revision,
					repo = item.repo,
					path = item.path,
					choice = "keep_present",
				}),
				"ws-conflict-keep-" .. key_suffix
			)
		)
		table.insert(
			meta_items,
			ui.button(
				"Delete file",
				kit.dispatch({
					kind = "workspace_conflicts_apply_manual_resolution",
					project = project,
					snapshot_revision = snapshot_revision,
					repo = item.repo,
					path = item.path,
					choice = "delete",
				}),
				"ws-conflict-delete-" .. key_suffix
			)
		)
	end

	if item.can_open_editor then
		table.insert(
			meta_items,
			ui.button(
				"Open in editor",
				kit.dispatch({
					kind = "workspace_conflicts_open_in_editor",
					project = project,
					snapshot_revision = snapshot_revision,
					repo = item.repo,
					path = item.path,
				}),
				"ws-conflict-open-" .. key_suffix
			)
		)
	end

	if #meta_items > 0 then
		local per_row = if compact then 2 else math.clamp(math.floor(available / 150), 2, 4)
		for _, line in chunk_rows(meta_items, per_row, "small") do
			table.insert(block_items, line)
		end
	end

	local preview = kit.non_empty(item.diff_preview)
	if preview then
		table.insert(block_items, ui.code(preview, "diff"))
	end

	return ui.style(ui.stack(block_items), { spacing = "small" })
end

local function render(_conflicts: any, window: heiko.Window, _nav: heiko.Navigation?): heiko.Piece
	local state = (window :: any).state
	local conflicts = if state then state.workspace_conflicts else nil
	if conflicts == nil then
		return ui.stack({})
	end

	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0))
	local count = #conflicts.conflicts
	local noun = if count == 1 then "file" else "files"

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Conflicts"), { text = "heading" }),
		ui.style(ui.text(string.format("%d %s", count, noun)), { text = "caption", tone = "bad" }),
	}
	local rail_shows_resolve = type(state) == "table"
		and type(state.workspace_rail) == "table"
		and state.workspace_rail.primary_action == "resolve_conflicts"
	if not rail_shows_resolve then
		if conflicts.resolving_with_agent then
			table.insert(
				header_items,
				ui.style(ui.text("Resolving with agent…"), { text = "caption", tone = "info" })
			)
		elseif count > 0 then
			table.insert(
				header_items,
				ui.style(
					ui.button(
						"Resolve with agent",
						kit.dispatch({
							kind = "workspace_conflicts_resolve_with_agent",
							project = conflicts.project,
							snapshot_revision = conflicts.snapshot_revision,
							provider = conflicts.selected_model.provider,
							model = conflicts.selected_model.model,
							effort = conflicts.selected_model.effort,
							speed = conflicts.selected_model.speed,
						}),
						"ws-conflicts-resolve-agent"
					),
					{ selected = true, variant = "primary" }
				)
			)
		end
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_items), { spacing = "small" }),
	}

	local local_error = kit.non_empty(conflicts.local_error)
	if local_error then
		table.insert(sections, ui.style(ui.text(local_error), { tone = "bad" }))
	end

	if #conflicts.colliding_runs > 0 then
		local quick_buttons: { heiko.Piece } = {}
		for _, run in conflicts.colliding_runs do
			local short = truncate_label(run.title, 20)
			table.insert(
				quick_buttons,
				ui.button(
					"Exclude " .. short,
					kit.dispatch({
						kind = "workspace_conflicts_exclude_run",
						project = conflicts.project,
						snapshot_revision = conflicts.snapshot_revision,
						run = run.id,
					}),
					"ws-conflict-exclude-" .. run.id
				)
			)
		end
		local per_row = if compact then 2 else math.clamp(math.floor(available / 160), 2, 4)
		for _, line in chunk_rows(quick_buttons, per_row, "small") do
			table.insert(sections, line)
		end
	end

	for _, item in conflicts.conflicts do
		table.insert(
			sections,
			render_conflict_block(
				conflicts.project,
				conflicts.snapshot_revision,
				item,
				conflicts.multi_repo,
				compact,
				available
			)
		)
	end

	return ui.style(ui.stack(sections), { spacing = "normal" })
end

return table.freeze({ render = render })
