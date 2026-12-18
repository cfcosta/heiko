--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function change_kind_letter(kind: heiko.VcsChangeKind): string
	if kind == "added" then
		return "A"
	elseif kind == "removed" then
		return "D"
	end
	return "M"
end

local function change_kind_tone(kind: heiko.VcsChangeKind): "good" | "info" | "bad"
	if kind == "added" then
		return "good"
	elseif kind == "removed" then
		return "bad"
	end
	return "info"
end

local function file_stat_text(file: heiko.VcsFileRow): string
	if file.binary then
		return "binary"
	end
	if file.added == 0 and file.removed == 0 and file.metadata ~= nil and file.metadata ~= "" then
		return file.metadata
	end
	return string.format("+%d −%d", file.added, file.removed)
end

local function render_file_row(
	card: heiko.VcsCard,
	file: heiko.VcsFileRow,
	interactive: boolean,
	compact: boolean,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local stat = file_stat_text(file)
	local header_parts: { heiko.Piece } = {
		ui.style(ui.text(change_kind_letter(file.kind)), {
			text = "caption",
			tone = change_kind_tone(file.kind),
		}),
	}

	if interactive then
		local btn_label = if compact
			then string.format("%s (%s)", file.path, stat)
			else file.path
		table.insert(
			header_parts,
			ui.style(
				ui.button(
					btn_label,
					{
						kind = "vcs_cards_toggle_file",
						call_id = card.call_id,
						file_id = file.file_id,
					},
					"vcs-file-" .. file.file_id
				),
				{
					selected = file.expanded,
					accessible_name = file.path,
					variant = "ghost",
				}
			)
		)
	else
		table.insert(header_parts, kit.body(file.path))
	end

	if file.conflicted then
		table.insert(header_parts, ui.style(ui.badge("Conflict"), { tone = "bad" }))
	end

	if not compact or not interactive then
		table.insert(header_parts, kit.caption(stat))
	end

	local row_items: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small", align = "center" }),
	}

	if interactive and file.expanded then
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

local function render_change_detail(change: heiko.VcsChangeRow): heiko.Piece
	local items: { heiko.Piece } = {
		kit.body(change.description),
		ui.style(
			ui.row({
				kit.caption("change"),
				kit.mono(change.change_id),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		),
		ui.style(
			ui.row({
				kit.caption("commit"),
				kit.mono(change.commit_id),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		),
	}
	if #change.state > 0 then
		local state_parts: { string } = {}
		for _, item in change.state do
			table.insert(state_parts, item)
		end
		table.insert(
			items,
			ui.style(
				ui.row({
					kit.caption("state"),
					kit.mono(table.concat(state_parts, " · ")),
				}),
				{ justify = "between", align = "center", spacing = "small" }
			)
		)
	end
	if #change.bookmarks > 0 then
		local bm_parts: { string } = {}
		for _, item in change.bookmarks do
			table.insert(bm_parts, item)
		end
		table.insert(
			items,
			ui.style(
				ui.row({
					kit.caption("bookmarks"),
					kit.mono(table.concat(bm_parts, ", "), "good"),
				}),
				{ justify = "between", align = "center", spacing = "small" }
			)
		)
	end
	return ui.style(ui.stack(items), { surface = "card", spacing = "small" })
end

local function render_log_change(
	card: heiko.VcsCard,
	change: heiko.VcsChangeRow,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local left_parts: { heiko.Piece } = {
		kit.mono(change.short_id),
		ui.style(
			ui.button(
				change.first_line,
				{
					kind = "vcs_cards_pick_change",
					call_id = card.call_id,
					change_id = change.change_id,
				},
				"vcs-change-" .. card.call_id .. "-" .. change.change_id
			),
			{
				selected = change.selected,
				accessible_name = change.change_id,
				variant = "ghost",
				grow = true,
			}
		),
	}
	local right_parts: { heiko.Piece } = {}
	if change.working_copy then
		table.insert(right_parts, ui.style(ui.badge("@"), { tone = "info" }))
	end
	if change.conflict then
		table.insert(right_parts, ui.style(ui.badge("Conflict"), { tone = "bad" }))
	end
	if change.divergent then
		table.insert(right_parts, ui.style(ui.badge("divergent"), { tone = "warn" }))
	end
	if change.empty then
		table.insert(right_parts, ui.style(ui.badge("empty"), { tone = "neutral" }))
	end
	if not compact then
		for _, bookmark in change.bookmarks do
			table.insert(right_parts, ui.style(ui.badge(bookmark), { tone = "good" }))
		end
	end

	local row_piece: heiko.Piece = if #right_parts > 0
		then ui.style(
			ui.row({
				ui.style(ui.row(left_parts), { spacing = "small", align = "center", grow = true }),
				ui.style(ui.row(right_parts), { spacing = "small", align = "center" }),
			}),
			-- No `justify = "between"`: its spacer would take half of the
			-- width from the growing left side.
			{ align = "center", spacing = "small" }
		)
		else ui.style(ui.row(left_parts), { spacing = "small", align = "center" })

	local items: { heiko.Piece } = { row_piece }
	if change.selected then
		table.insert(items, render_change_detail(change))
	end
	return kit.stack(items, "small")
end

local function render_card(
	card: heiko.VcsCard,
	compact: boolean,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local left_head: { heiko.Piece } = {
		kit.mono(card.tool, "info"),
	}
	if card.subject ~= "" then
		table.insert(left_head, kit.body(card.subject))
	end
	if card.warning ~= nil and card.warning ~= "" then
		local tone: "bad" | "warn" = if card.warning == "conflicts" then "bad" else "warn"
		table.insert(left_head, ui.style(ui.badge(card.warning), { tone = tone }))
	end
	local right_head: { heiko.Piece } = {}
	if #card.receipt > 0 then
		local receipt_parts: { string } = {}
		for _, item in card.receipt do
			table.insert(receipt_parts, item)
		end
		table.insert(
			right_head,
			kit.caption(table.concat(receipt_parts, " · "))
		)
	end

	local head_row: heiko.Piece = if not compact and #right_head > 0
		then ui.style(
			ui.row({
				ui.style(ui.row(left_head), { spacing = "small", align = "center" }),
				ui.style(ui.row(right_head), { spacing = "small", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		)
		else ui.style(
			if compact then ui.stack(left_head) else ui.row(left_head),
			{ spacing = "small" }
		)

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
			ui.style(
				ui.text(string.format("? %s · %s", large.path, large.summary)),
				{ text = "caption", tone = "warn" }
			)
		)
	end

	if card.kind == "log" then
		if #card.changes == 0 then
			table.insert(sections, kit.caption("No changes yet."))
		else
			for _, change in card.changes do
				table.insert(sections, render_log_change(card, change, compact, nav))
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
		table.insert(
			sections,
			render_file_row(card, file, interactive_files, compact, nav, children)
		)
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
		table.insert(
			sections,
			ui.style(
				ui.text("cut at 50 KB: files past the cut are not listed"),
				{ text = "caption" }
			)
		)
	end

	return kit.stack(sections, "small")
end

local function find_card(cards: heiko.VcsCards?, call_id: string): heiko.VcsCard?
	if cards == nil then
		return nil
	end
	for _, card in cards.cards do
		if card.call_id == call_id then
			return card
		end
	end
	return nil
end

local function render(
	cards: heiko.VcsCards,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state_cards = (window :: any).state and (window :: any).state.vcs_cards
	local active_cards: heiko.VcsCards = if state_cards ~= nil then state_cards else cards
	local compact = window.viewport.width < 720
	local items: { heiko.Piece } = {}
	for _, card in active_cards.cards do
		table.insert(items, render_card(card, compact, nav, children))
	end
	return kit.stack(items, "small")
end

return table.freeze({
	render = render,
	render_card = render_card,
	find_card = find_card,
})
