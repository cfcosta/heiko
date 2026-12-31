--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")

export type VcsChangeKind = "added" | "removed" | "modified"
export type VcsFileRow = {
	file_id: string, path: string, kind: VcsChangeKind, added: number, removed: number,
	conflicted: boolean, binary: boolean, metadata: string?, expanded: boolean, diff_slot: string?, empty_note: string?,
}
type VcsChangeRow = {
	change_id: string, short_id: string, commit_id: string, first_line: string, description: string,
	working_copy: boolean, conflict: boolean, divergent: boolean, empty: boolean,
	bookmarks: { string }, state: { string }, selected: boolean,
}
type VcsCard = {
	call_id: string, tool: string, kind: "status" | "diff" | "show" | "log" | "commit" | "confirm" | "fallback",
	subject: string, receipt: { string }, warning: string?, files: { VcsFileRow }, more_files: number,
	truncated: boolean, too_large: { { path: string, summary: string } }, changes: { VcsChangeRow },
	more_changes: boolean, author: string?, parents: { string }, fallback_note: string?,
}
export type View = { cards: { VcsCard } }

local function change_kind_tone(kind: VcsChangeKind): "good" | "info" | "bad"
	if kind == "added" then
		return "good"
	elseif kind == "removed" then
		return "bad"
	end
	return "info"
end

local function file_stat_text(file: VcsFileRow): string
	if file.binary then
		return "binary"
	end
	if file.added == 0 and file.removed == 0 and file.metadata ~= nil and file.metadata ~= "" then
		return file.metadata
	end
	return string.format("+%d −%d", file.added, file.removed)
end

-- A row with a `toggle` opens on its diff.
local function render_file(
	file: VcsFileRow,
	toggle: kit.DispatchPayload?,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local stat = file_stat_text(file)
	local header_parts: { heiko.Piece } = {
		kit.caption(kit.change_kind_letter(file.kind), change_kind_tone(file.kind)),
	}

	if toggle then
		local btn_label = if compact
			then string.format("%s (%s)", file.path, stat)
			else file.path
		table.insert(
			header_parts,
			kit.style(
				kit.button(
					btn_label,
					kit.dispatch(toggle),
					"vcs-file-" .. file.file_id,
					"ghost"
				),
				{
					selected = file.expanded,
					grow = true,
					accessible_name = file.path,
				}
			)
		)
	else
		table.insert(header_parts, kit.grow(kit.body(file.path)))
	end

	if file.conflicted then
		table.insert(header_parts, kit.badge("Conflict", "bad"))
	end

	if not compact or not toggle then
		table.insert(header_parts, kit.caption(stat))
	end

	local row_items: { heiko.Piece } = {
		kit.action_row(header_parts),
	}

	if toggle and file.expanded then
		if file.diff_slot ~= nil then
			local mounted = children[file.diff_slot]
			if mounted ~= nil then
				table.insert(row_items, mounted)
			else
				table.insert(
					row_items,
					kit.caption("The selected diff is unavailable.", "warn")
				)
			end
		elseif file.empty_note ~= nil and file.empty_note ~= "" then
			table.insert(row_items, kit.caption(file.empty_note))
		else
			table.insert(row_items, kit.caption("No lines changed."))
		end
	end

	return kit.stack(row_items, "small")
end

local function render_change_detail(change: VcsChangeRow): heiko.Piece
	local function field(name: string, value: string, tone: kit.Tone?): heiko.Piece
		return kit.row({
			kit.caption(name),
			kit.grow(kit.mono(value, tone)),
		}, "small", "center")
	end
	local items: { heiko.Piece } = {
		kit.body(change.description),
		field("change", change.change_id),
		field("commit", change.commit_id),
	}
	if #change.state > 0 then
		table.insert(items, field("state", table.concat(change.state, " · ")))
	end
	if #change.bookmarks > 0 then
		table.insert(items, field("bookmarks", table.concat(change.bookmarks, ", "), "good"))
	end
	return kit.card(items, "small")
end

local function render_log_change(
	card: VcsCard,
	change: VcsChangeRow,
	compact: boolean
): heiko.Piece
	local left_parts: { heiko.Piece } = {
		kit.mono(change.short_id),
		kit.style(
			kit.button(
				change.first_line,
				kit.dispatch({
					kind = "vcs_cards_pick_change",
					call_id = card.call_id,
					change_id = change.change_id,
				}),
				"vcs-change-" .. card.call_id .. "-" .. change.change_id,
				"ghost"
			),
			{
				selected = change.selected,
				accessible_name = change.change_id,
				grow = true,
			}
		),
	}
	local right_parts: { heiko.Piece } = {}
	if change.working_copy then
		table.insert(right_parts, kit.badge("@", "info"))
	end
	if change.conflict then
		table.insert(right_parts, kit.badge("Conflict", "bad"))
	end
	if change.divergent then
		table.insert(right_parts, kit.badge("divergent", "warn"))
	end
	if change.empty then
		table.insert(right_parts, kit.badge("empty", "neutral"))
	end
	if not compact then
		for _, bookmark in change.bookmarks do
			table.insert(right_parts, kit.badge(bookmark, "good"))
		end
	end

	local items: { heiko.Piece } = { kit.with_trailing(left_parts, right_parts) }
	if change.selected then
		table.insert(items, render_change_detail(change))
	end
	return kit.stack(items, "small")
end

local function render_card(
	card: VcsCard,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local left_head: { heiko.Piece } = {
		kit.mono(card.tool, "info"),
	}
	if card.subject ~= "" then
		table.insert(left_head, kit.style(kit.body(card.subject), { grow = not compact }))
	end
	if card.warning ~= nil and card.warning ~= "" then
		local tone: "bad" | "warn" = if card.warning == "conflicts" then "bad" else "warn"
		table.insert(left_head, kit.badge(card.warning, tone))
	end
	local right_head: { heiko.Piece } = {}
	if not compact and #card.receipt > 0 then
		table.insert(right_head, kit.caption(table.concat(card.receipt, " · ")))
	end
	local head_row = if compact
		then kit.stack(left_head, "small")
		else kit.with_trailing(left_head, right_head)
	local sections: { heiko.Piece } = { head_row }

	if card.kind == "fallback" then
		local note = if card.fallback_note ~= nil and card.fallback_note ~= ""
			then card.fallback_note
			else "VCS card details are unavailable."
		table.insert(sections, kit.caption(note, "warn"))
		return kit.stack(sections, "small")
	end

	if card.author ~= nil and card.author ~= "" then
		table.insert(sections, kit.caption("author " .. card.author))
	end
	for _, parent in card.parents do
		table.insert(sections, kit.caption("parent " .. parent))
	end

	for _, large in card.too_large do
		table.insert(
			sections,
			kit.caption(string.format("? %s · %s", large.path, large.summary), "warn")
		)
	end

	if card.kind == "log" then
		if #card.changes == 0 then
			table.insert(sections, kit.caption("No changes yet."))
		else
			for _, change in card.changes do
				table.insert(sections, render_log_change(card, change, compact))
			end
		end
		if card.more_changes then
			table.insert(
				sections,
				kit.caption("older changes are past the call's limit")
			)
		end
		return kit.stack(sections, "small")
	end

	local interactive_files = card.kind == "diff" or card.kind == "status"
	for _, file in card.files do
		local toggle: kit.DispatchPayload? = if interactive_files
			then { kind = "vcs_cards_toggle_file", call_id = card.call_id, file_id = file.file_id }
			else nil
		table.insert(sections, render_file(file, toggle, compact, children))
	end
	if card.kind == "diff" and #card.files == 0 then
		table.insert(sections, kit.caption("No changes."))
	end
	if card.more_files > 0 then
		local noun = if card.more_files == 1 then "more file" else "more files"
		table.insert(
			sections,
			kit.caption(string.format("+ %d %s", card.more_files, noun))
		)
	end
	if card.truncated then
		table.insert(sections, kit.caption("cut at 50 KB: files past the cut are not listed"))
	end

	return kit.stack(sections, "small")
end

return table.freeze({ render_card = render_card, render_file = render_file })
