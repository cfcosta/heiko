--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local chunk_rows = kit.chunk_rows

local function landing_selection_key(repo_id: string, landing_id: string): string
	return string.format("landed:%s:%s", repo_id, landing_id)
end

local function plural(count: number, singular: string, plural_word: string): string
	if count == 1 then
		return string.format("%d %s", count, singular)
	end
	return string.format("%d %s", count, plural_word)
end

local function state_tag(state: heiko.VcsLandedState): string
	if state == "ready" then
		return "ready"
	elseif state == "empty" then
		return "empty"
	else
		return "unavailable"
	end
end

local function render_selector(
	landed: heiko.VcsLanded,
	compact: boolean,
	available: number,
	nav: heiko.Navigation
): { heiko.Piece }
	local buttons: { heiko.Piece } = {}
	for _, summary in landed.landings do
		local sel_key = landing_selection_key(summary.repo_id, summary.landing_id)
		local selected = landed.selected_landing == sel_key
		local label = string.format(
			"%s · %s (%s)",
			summary.repo_name,
			summary.landing_id,
			state_tag(summary.state)
		)
		local btn_key = string.format("vcs-landed-select-%s-%s", summary.repo_id, summary.landing_id)
		table.insert(
			buttons,
			ui.style(
				ui.button(
					label,
					{
						kind = "vcs_landed_select",
						repo_id = summary.repo_id,
						landing_id = summary.landing_id,
					},
					btn_key
				),
				{
					selected = selected,
					accessible_name = string.format("Landing %s %s", summary.repo_id, summary.landing_id),
				}
			)
		)
	end
	local per_row = if compact then 1 else math.clamp(math.floor(available / 220), 1, 4)
	return chunk_rows(buttons, per_row, "small")
end

local function render_change_row(change: heiko.VcsLandedChange): heiko.Piece
	local flags: { string } = {}
	if change.is_tip then
		table.insert(flags, "tip")
	end
	if change.conflict then
		table.insert(flags, "conflict")
	end
	if change.divergent then
		table.insert(flags, "divergent")
	end
	if change.empty then
		table.insert(flags, "empty")
	end
	for _, bookmark in change.bookmarks do
		table.insert(flags, bookmark)
	end

	local suffix = if #flags > 0 then " [" .. table.concat(flags, ", ") .. "]" else ""
	local line = string.format("%s %s%s", change.short_id, change.first_line, suffix)
	return kit.caption(line)
end

local function render_file_row(
	summary: heiko.VcsLandedSummary,
	file: heiko.VcsLandedFile,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local markers: { string } = {}
	if file.conflicted then
		table.insert(markers, "conflict")
	end
	if file.binary then
		table.insert(markers, "binary")
	end
	local marker_suffix = if #markers > 0 then " · " .. table.concat(markers, ", ") else ""
	local label = string.format(
		"%s %s (+%d -%d)%s",
		kit.change_kind_letter(file.kind),
		file.path,
		file.added,
		file.removed,
		marker_suffix
	)
	local row_key = "vcs-landed-file-" .. file.file_key
	local accessible = string.format("Landed file %s/%s", summary.repo_id, file.path)

	local parts: { heiko.Piece } = {
		ui.style(
			ui.button(
				label,
				{
					kind = "vcs_landed_toggle_file",
					repo_id = summary.repo_id,
					landing_id = summary.landing_id,
					path = file.path,
				},
				row_key
			),
			{
				selected = file.expanded,
				accessible_name = accessible,
			}
		),
	}

	if file.expanded then
		local slot = if file.diff_slot ~= nil then children[file.diff_slot] else nil
		if slot ~= nil then
			table.insert(parts, slot)
		else
			table.insert(
				parts,
				kit.caption("Landed diff is unavailable.", "warn")
			)
		end
	end

	return kit.stack(parts, "small")
end

local function render_selected_summary(
	summary: heiko.VcsLandedSummary,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local meta_line = string.format(
		"%s · rev %s · %s · %s",
		summary.repo_name,
		summary.landing_revision,
		plural(summary.change_count, "change", "changes"),
		plural(summary.file_count, "file", "files")
	)
	local items: { heiko.Piece } = {
		kit.caption(meta_line),
	}

	if summary.state == "unavailable" then
		local reason = if summary.unavailable_reason and summary.unavailable_reason ~= ""
			then summary.unavailable_reason
			else "Landed changes are unavailable."
		table.insert(items, kit.caption(reason, "warn"))
		return kit.stack(items, "small")
	end

	if summary.state == "empty" then
		table.insert(
			items,
			kit.caption("Verified empty landing (0 changes).")
		)
		return kit.stack(items, "small")
	end

	for _, change in summary.changes do
		table.insert(items, render_change_row(change))
	end

	for _, file in summary.files do
		table.insert(items, render_file_row(summary, file, nav, children))
	end

	if summary.truncated then
		table.insert(
			items,
			kit.caption("Additional landed entries were omitted.")
		)
	end

	return kit.stack(items, "small")
end

local function render(
	landed: heiko.VcsLanded,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state_landed = (window :: any).state and (window :: any).state.vcs_landed
	local active_landed: heiko.VcsLanded = if state_landed ~= nil then state_landed else landed
	local compact = window.viewport.width < 720
	local available = math.max(
		220,
		window.viewport.width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0) - (if compact then 24 else 64)
	)

	local header_items: { heiko.Piece } = {
		kit.heading("Landed changes"),
		kit.caption(active_landed.owner),
		kit.caption(plural(#active_landed.landings, "landing", "landings")),
	}

	local items: { heiko.Piece } = {
		kit.row(header_items, "small"),
	}

	for _, row_piece in render_selector(active_landed, compact, available, nav) do
		table.insert(items, row_piece)
	end

	local active: heiko.VcsLandedSummary? = nil
	for _, summary in active_landed.landings do
		if active_landed.selected_landing == landing_selection_key(summary.repo_id, summary.landing_id) then
			active = summary
			break
		end
	end

	if active ~= nil then
		table.insert(items, render_selected_summary(active, nav, children))
	end

	return kit.stack(items, "small")
end

return table.freeze({ render = render })
