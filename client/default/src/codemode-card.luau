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

-- The footer pairs a description with controls. At phone widths give the
-- controls their own line.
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

	local bits: { string } = {}
	if row.ms ~= nil then table.insert(bits, tostring(row.ms) .. " ms") end
	if row.cost_label ~= nil and row.cost_label ~= "" then table.insert(bits, row.cost_label) end
	if row.status == "running" then
		table.insert(bits, "running")
	elseif row.status == "error" then
		table.insert(bits, "failed")
	end
	if row.usage_uncertain then table.insert(bits, "final usage unknown") end

	local sections = {
		kit.tool_line({
			tool = row.name, subject = row.args_preview, receipt = table.concat(bits, " · "),
			bad = row.status == "error",
			toggle = {
				label = accessible_title,
				action = { kind = "codemode_toggle_nested", call_id = call_id, inner_id = row.inner_id },
				key = "codemode-nested-" .. row.scoped_key,
			},
		}),
	}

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
	local receipt_label = toggle_receipt_label(card)
	local sections = {
		kit.tool_line({
			tool = "codemode", subject = card.subject, bad = card.source_kind == "malformed",
			receipt = if card.failed ~= nil and card.failed ~= "" then card.failed else receipt_label,
			toggle = {
				label = (if card.calls_open then "Hide " else "Show ") .. title .. " (" .. receipt_label .. ")",
				action = { kind = "codemode_toggle_calls", call_id = card.call_id },
				key = "codemode-calls-" .. card.call_id,
			},
		}),
	}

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
			kit.stack(card_sections, "small")
		)
	end

	return kit.stack(sections, "small")
end

return table.freeze({ render_card = render_card })
