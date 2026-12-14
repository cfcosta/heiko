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

local function landing_selection_key(repo_id: string, landing_id: string): string
	return string.format("landed:%s:%s", repo_id, landing_id)
end

local function file_kind_letter(kind: heiko.VcsLandedFileKind): string
	if kind == "added" then
		return "A"
	elseif kind == "removed" then
		return "D"
	else
		return "M"
	end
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
					nav.vcs_landed({
						kind = "select_landing",
						repo_id = summary.repo_id,
						landing_id = summary.landing_id,
					}),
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
	return ui.style(ui.text(line), { text = "caption" })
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
		file_kind_letter(file.kind),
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
				nav.vcs_landed({
					kind = "toggle_file",
					repo_id = summary.repo_id,
					landing_id = summary.landing_id,
					path = file.path,
				}),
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
				ui.style(ui.text("Landed diff is unavailable."), { text = "caption", tone = "warn" })
			)
		end
	end

	return ui.style(ui.stack(parts), { spacing = "small" })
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
		ui.style(ui.text(meta_line), { text = "caption" }),
	}

	if summary.state == "unavailable" then
		local reason = if summary.unavailable_reason and summary.unavailable_reason ~= ""
			then summary.unavailable_reason
			else "Landed changes are unavailable."
		table.insert(items, ui.style(ui.text(reason), { text = "caption", tone = "warn" }))
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	if summary.state == "empty" then
		table.insert(
			items,
			ui.style(ui.text("Verified empty landing (0 changes)."), { text = "caption" })
		)
		return ui.style(ui.stack(items), { spacing = "small" })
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
			ui.style(ui.text("Additional landed entries were omitted."), { text = "caption" })
		)
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	landed: heiko.VcsLanded,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local available = math.max(
		220,
		window.viewport.width - (if window.sidebar then 244 else 0) - (if compact then 24 else 64)
	)

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Landed changes"), { text = "heading" }),
		ui.style(ui.text(landed.owner), { text = "caption" }),
		ui.style(ui.text(plural(#landed.landings, "landing", "landings")), { text = "caption" }),
	}

	local items: { heiko.Piece } = {
		ui.style(ui.row(header_items), { spacing = "small" }),
	}

	for _, row_piece in render_selector(landed, compact, available, nav) do
		table.insert(items, row_piece)
	end

	local active: heiko.VcsLandedSummary? = nil
	for _, summary in landed.landings do
		if landed.selected_landing == landing_selection_key(summary.repo_id, summary.landing_id) then
			active = summary
			break
		end
	end

	if active ~= nil then
		table.insert(items, render_selected_summary(active, nav, children))
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({ render = render })
