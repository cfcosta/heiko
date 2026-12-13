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
	if utf8.len(raw) == nil or (utf8.len(raw) :: number) <= max_chars then
		return raw
	end
	local cutoff = utf8.offset(raw, max_chars)
	if cutoff == nil then
		return raw
	end
	return string.sub(raw, 1, cutoff - 1) .. "…"
end

local function conflict_key(repo: string, path: string): string
	return repo .. ":" .. path
end

local function render_conflict_block(
	item: heiko.WorkspaceConflictItem,
	multi_repo: boolean,
	compact: boolean,
	available: number,
	nav: heiko.Navigation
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
				nav.workspace_conflicts({
					kind = "apply_manual_resolution",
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
				nav.workspace_conflicts({
					kind = "apply_manual_resolution",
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
				nav.workspace_conflicts({
					kind = "apply_manual_resolution",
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
				nav.workspace_conflicts({
					kind = "open_in_editor",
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

	if item.diff_preview and item.diff_preview ~= "" then
		table.insert(block_items, ui.style(ui.text(item.diff_preview), { text = "caption" }))
	end

	return ui.style(ui.stack(block_items), { spacing = "small" })
end

local function render(
	conflicts: heiko.WorkspaceConflicts,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if window.sidebar then 244 else 0))
	local count = #conflicts.conflicts
	local noun = if count == 1 then "file" else "files"

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Conflicts"), { text = "heading" }),
		ui.style(ui.text(string.format("%d %s", count, noun)), { text = "caption", tone = "bad" }),
	}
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
					nav.workspace_conflicts({
						kind = "resolve_with_agent",
						provider = conflicts.selected_model.provider,
						model = conflicts.selected_model.model,
					}),
					"ws-conflicts-resolve-agent"
				),
				{ selected = true }
			)
		)
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_items), { spacing = "small" }),
	}

	if conflicts.local_error and conflicts.local_error ~= "" then
		table.insert(sections, ui.style(ui.text(conflicts.local_error), { tone = "bad" }))
	end

	if #conflicts.colliding_runs > 0 then
		local quick_buttons: { heiko.Piece } = {}
		for _, run in conflicts.colliding_runs do
			local short = truncate_label(run.title, 20)
			table.insert(
				quick_buttons,
				ui.button(
					"Exclude " .. short,
					nav.workspace_conflicts({ kind = "exclude_run", run = run.id }),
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
		table.insert(sections, render_conflict_block(item, conflicts.multi_repo, compact, available, nav))
	end

	return ui.style(ui.stack(sections), { spacing = "normal" })
end

return table.freeze({ render = render })
