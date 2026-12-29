--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
type CodemodeNestedStatus = "running" | "ok" | "error" | "unknown"
type CodemodeNestedCallRow = {
	inner_id: string, scoped_key: string, name: string, args_preview: string, status: CodemodeNestedStatus,
	ms: number?, error: string?, cost_label: string?, usage_uncertain: boolean, progress: string?,
	marks: { string }, expanded: boolean, body_slot: string?,
}
type CodemodeCallCard = {
	call_id: string, source_kind: "live" | "stored" | "malformed", subject: string, receipt: { string },
	failed: string?, elapsed_label: string?, rows: { CodemodeNestedCallRow }, complete: boolean,
	calls_open: boolean, code_open: boolean, printed_open: boolean, script_text: string?,
	printed_lines: { string }, store: { saved: number, deleted: number }?, has_script: boolean, has_printed: boolean,
}
export type View = { cards: { CodemodeCallCard } }

local ui = heiko.ui

local function nested_verb_tone(status: CodemodeNestedStatus): "neutral" | "good" | "warn" | "bad" | "info"
	if status == "error" then
		return "bad"
	elseif status == "unknown" then
		return "warn"
	end
	return "info"
end

local function nested_tool_icon(name: string, status: CodemodeNestedStatus): string
	if status == "running" then
		return "spinner"
	elseif status == "error" then
		return "failed"
	elseif status == "unknown" then
		return "question"
	end
	if name == "read" or name == "write" or name == "edit" or name == "patch" then
		return "issues"
	elseif string.sub(name, 1, 4) == "vcs_" or string.sub(name, 1, 4) == "git_" or string.sub(name, 1, 3) == "jj_" then
		return "repo"
	elseif name == "grep" or name == "search" or name == "find" or name == "glob" then
		return "search"
	elseif name == "bash" or name == "sh" or name == "shell" or name == "exec" then
		return "terminal"
	elseif name == "ls" or name == "list" or name == "tree" then
		return "runs"
	end
	return "plug"
end

-- The header, nested calls and receipt footer all pair a description
-- with controls. At phone widths give the controls their own line.
local function receipt(compact: boolean, left: { heiko.Piece }, right: { heiko.Piece }): heiko.Piece
	if compact then
		local items = table.clone(left)
		for _, piece in right do
			table.insert(items, piece)
		end
		return kit.stack(items, "small")
	end
	local groups: { heiko.Piece } = {}
	if #left > 0 then
		table.insert(groups, kit.row(left, "small", "center"))
	end
	if #right > 0 then
		table.insert(groups, kit.row(right, "small", "center"))
	end
	return kit.between(groups, "small", "center")
end

local function render_nested_row(
	call_id: string,
	row: CodemodeNestedCallRow,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local accessible_title = if row.args_preview ~= ""
		then row.name .. " " .. row.args_preview
		elseif row.name ~= "" then row.name
		else "Toggle nested call"

	local left_parts: { heiko.Piece } = {
		ui.style(
			ui.button(
				row.name,
				{
					kind = "codemode_toggle_nested",
					call_id = call_id,
					inner_id = row.inner_id,
				},
				"codemode-nested-" .. row.scoped_key
			),
			{
				variant = "ghost",
				tone = nested_verb_tone(row.status),
				icon = nested_tool_icon(row.name, row.status),
				selected = row.expanded,
				accessible_name = accessible_title,
			}
		),
	}

	if row.args_preview ~= "" then
		table.insert(left_parts, kit.mono(row.args_preview))
	end

	local right_parts: { heiko.Piece } = {}
	local receipt_bits: { string } = {}
	if row.ms ~= nil then
		table.insert(receipt_bits, tostring(row.ms) .. " ms")
	end
	if row.cost_label ~= nil and row.cost_label ~= "" then
		table.insert(receipt_bits, row.cost_label)
	end
	if #receipt_bits > 0 then
		table.insert(
			right_parts,
			kit.caption(table.concat(receipt_bits, " · "))
		)
	end
	if row.status == "running" then
		table.insert(right_parts, kit.caption("running", "info"))
	elseif row.status == "error" then
		table.insert(right_parts, kit.caption("failed", "bad"))
	end
	if row.usage_uncertain then
		table.insert(right_parts, kit.caption("final usage unknown", "warn"))
	end

	local sections = { receipt(compact, left_parts, right_parts) }

	if #row.marks > 0 then
		local mark_pieces: { heiko.Piece } = {}
		for _, mark in row.marks do
			table.insert(mark_pieces, ui.style(ui.badge(mark), { tone = "warn" }))
		end
		table.insert(sections, if compact then kit.stack(mark_pieces, "small") else kit.row(mark_pieces, "small", "center"))
	end

	if row.progress ~= nil and row.progress ~= "" then
		table.insert(sections, kit.caption(row.progress))
	end

	if row.error ~= nil and row.error ~= "" then
		table.insert(sections, kit.caption(row.error, "bad"))
	end

	if row.expanded then
		local slot_mount: heiko.Piece? = if row.body_slot ~= nil then children[row.body_slot] else nil
		if slot_mount ~= nil then
			table.insert(sections, slot_mount)
		else
			local detail_items: { heiko.Piece } = {
				kit.caption("Call " .. row.scoped_key),
			}
			if row.args_preview ~= "" then
				table.insert(detail_items, kit.mono(row.args_preview))
			end
			if row.error ~= nil and row.error ~= "" then
				table.insert(detail_items, kit.caption(row.error, "bad"))
			end
			table.insert(sections, ui.style(ui.stack(detail_items), { spacing = "none", surface = "inset" }))
		end
	end

	return kit.stack(sections, "none")
end

local function toggle_receipt_label(card: CodemodeCallCard): string
	if #card.receipt > 0 then
		return table.concat(card.receipt, " · ")
	end
	local count = #card.rows
	if count == 1 then
		return "1 call"
	elseif count > 1 then
		return tostring(count) .. " calls"
	end
	return "calls"
end

local function render_card(
	card: CodemodeCallCard,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local title = if card.subject ~= "" then "codemode " .. card.subject else "codemode"
	local tone: "info" | "bad" = if card.source_kind == "malformed" then "bad" else "info"
	local left_parts = { kit.mono(title, tone) }
	local right_parts: { heiko.Piece } = {}
	if card.failed ~= nil and card.failed ~= "" then
		table.insert(right_parts, kit.caption(card.failed, "bad"))
	end

	local receipt_label = toggle_receipt_label(card)
	local accessible_toggle = (if card.calls_open then "Hide " else "Show ") .. title .. " (" .. receipt_label .. ")"
	table.insert(
		right_parts,
		ui.style(
			ui.button(
				receipt_label,
				{
					kind = "codemode_toggle_calls",
					call_id = card.call_id,
				},
				"codemode-calls-" .. card.call_id
			),
			{
				variant = "ghost",
				icon = if card.calls_open then "down" else "chevron",
				selected = card.calls_open,
				accessible_name = accessible_toggle,
			}
		)
	)

	local sections = { receipt(compact, left_parts, right_parts) }

	if card.calls_open then
		local card_sections: { heiko.Piece } = {}

		if #card.rows > 0 then
			local row_pieces: { heiko.Piece } = {}
			for _, row in card.rows do
				table.insert(row_pieces, render_nested_row(card.call_id, row, compact, children))
			end
			table.insert(card_sections, kit.stack(row_pieces, "small"))
		elseif card.source_kind == "malformed" then
			table.insert(
				card_sections,
				ui.style(ui.text("Stored codemode call details are unavailable or malformed."), {
					text = "caption",
					tone = "bad",
				})
			)
		else
			table.insert(card_sections, kit.caption("No nested calls recorded."))
		end

		if not card.complete then
			table.insert(
				card_sections,
				kit.caption("More calls were made than the result lists.")
			)
		end

		local footer_left: { heiko.Piece } = {}
		if card.store then
			table.insert(footer_left, kit.caption(string.format("%d saved · %d deleted", card.store.saved, card.store.deleted)))
		end
		if card.elapsed_label ~= nil and card.elapsed_label ~= "" then
			table.insert(footer_left, kit.caption(card.elapsed_label))
		end

		local footer_right: { heiko.Piece } = {}
		if card.has_printed then
			local label = if card.printed_open then "Hide what it printed" else "Show what it printed"
			table.insert(
				footer_right,
				ui.style(
					ui.button(
						label,
						{
							kind = "codemode_toggle_printed",
							call_id = card.call_id,
						},
						"codemode-printed-" .. card.call_id
					),
					{ variant = "ghost", selected = card.printed_open, accessible_name = label }
				)
			)
		end
		if card.has_script then
			local label = if card.code_open then "Hide the script" else "Show the script"
			table.insert(
				footer_right,
				ui.style(
					ui.button(
						label,
						{
							kind = "codemode_toggle_script",
							call_id = card.call_id,
						},
						"codemode-script-" .. card.call_id
					),
					{ variant = "ghost", selected = card.code_open, accessible_name = label }
				)
			)
		end

		if #footer_left > 0 or #footer_right > 0 then
			table.insert(card_sections, ui.rule())
			table.insert(card_sections, receipt(compact, footer_left, footer_right))
		end

		if card.printed_open and #card.printed_lines > 0 then
			local printed_pieces: { heiko.Piece } = {}
			for _, line in card.printed_lines do
				table.insert(printed_pieces, kit.mono(line))
			end
			table.insert(card_sections, ui.rule())
			table.insert(card_sections, kit.stack(printed_pieces, "none"))
		end

		if card.code_open and card.script_text ~= nil and card.script_text ~= "" then
			table.insert(card_sections, ui.rule())
			table.insert(card_sections, ui.code(card.script_text, "luau"))
		end

		table.insert(
			sections,
			ui.style(ui.stack(card_sections), { spacing = "small", surface = "card" })
		)
	end

	return kit.stack(sections, "small")
end

return table.freeze({ render_card = render_card })
