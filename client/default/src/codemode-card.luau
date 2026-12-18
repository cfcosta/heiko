--!strict

local heiko = require("heiko")
local kit = require("ui-kit")
local ui = heiko.ui

local function nested_verb_tone(status: heiko.CodemodeNestedStatus): "neutral" | "good" | "warn" | "bad" | "info"
	if status == "error" then
		return "bad"
	elseif status == "unknown" then
		return "warn"
	end
	return "info"
end

local function nested_tool_icon(name: string, status: heiko.CodemodeNestedStatus): string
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

local function render_nested_row(
	call_id: string,
	row: heiko.CodemodeNestedCallRow,
	_nav: heiko.Navigation,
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
		table.insert(left_parts, ui.style(ui.text(row.args_preview), { text = "mono" }))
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
			ui.style(ui.text(table.concat(receipt_bits, " · ")), { text = "caption" })
		)
	end
	if row.status == "running" then
		table.insert(right_parts, ui.style(ui.text("running"), { text = "caption", tone = "info" }))
	elseif row.status == "error" then
		table.insert(right_parts, ui.style(ui.text("failed"), { text = "caption", tone = "bad" }))
	end
	if row.usage_uncertain then
		table.insert(right_parts, ui.style(ui.text("final usage unknown"), { text = "caption", tone = "warn" }))
	end

	local header_row = if #right_parts > 0
		then ui.style(
			ui.row({
				ui.style(ui.row(left_parts), { spacing = "small", align = "center" }),
				ui.style(ui.row(right_parts), { spacing = "small", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		)
		else ui.style(ui.row(left_parts), { spacing = "small", align = "center" })

	local sections: { heiko.Piece } = { header_row }

	if #row.marks > 0 then
		local mark_pieces: { heiko.Piece } = {}
		for _, mark in row.marks do
			table.insert(mark_pieces, ui.style(ui.badge(mark), { tone = "warn" }))
		end
		table.insert(sections, ui.style(ui.row(mark_pieces), { spacing = "small", align = "center" }))
	end

	if row.progress ~= nil and row.progress ~= "" then
		table.insert(sections, ui.style(ui.text(row.progress), { text = "caption" }))
	end

	if row.error ~= nil and row.error ~= "" then
		table.insert(sections, ui.style(ui.text(row.error), { text = "caption", tone = "bad" }))
	end

	if row.expanded then
		local slot_mount: heiko.Piece? = if row.body_slot ~= nil then children[row.body_slot] else nil
		if slot_mount ~= nil then
			table.insert(sections, slot_mount)
		else
			local detail_items: { heiko.Piece } = {
				ui.style(ui.text("Call " .. row.scoped_key), { text = "caption" }),
			}
			if row.args_preview ~= "" then
				table.insert(detail_items, ui.style(ui.text(row.args_preview), { text = "mono" }))
			end
			if row.error ~= nil and row.error ~= "" then
				table.insert(detail_items, ui.style(ui.text(row.error), { text = "caption", tone = "bad" }))
			end
			table.insert(sections, ui.style(ui.stack(detail_items), { spacing = "none", surface = "inset" }))
		end
	end

	return ui.style(ui.stack(sections), { spacing = "none" })
end

local function toggle_receipt_label(card: heiko.CodemodeCallCard): string
	if #card.receipt > 0 then
		local parts: { string } = {}
		for _, item in card.receipt do
			table.insert(parts, item)
		end
		return table.concat(parts, " · ")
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
	card: heiko.CodemodeCallCard,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local left_parts: { heiko.Piece } = {
		ui.style(ui.text("{}"), { text = "mono" }),
	}

	if card.source_kind == "malformed" then
		table.insert(left_parts, ui.style(ui.badge("malformed"), { tone = "bad" }))
	end

	local verb_tone: "info" | "bad" = if card.source_kind == "malformed" then "bad" else "info"
	table.insert(left_parts, ui.style(ui.text("codemode"), { text = "mono", tone = verb_tone }))

	if card.subject ~= "" then
		table.insert(left_parts, ui.style(ui.text(card.subject), { text = "mono" }))
	end

	local right_parts: { heiko.Piece } = {}
	if card.failed ~= nil and card.failed ~= "" then
		table.insert(right_parts, ui.style(ui.text(card.failed), { text = "caption", tone = "bad" }))
	end

	local receipt_label = toggle_receipt_label(card)
	local chevron = if card.calls_open then "▴" else "▾"
	local toggle_text = receipt_label .. " " .. chevron
	local title = if card.subject ~= "" then "codemode " .. card.subject else "codemode"
	local accessible_toggle = (if card.calls_open then "Hide " else "Show ") .. title .. " (" .. receipt_label .. ")"
	table.insert(
		right_parts,
		ui.style(
			ui.button(
				toggle_text,
				{
					kind = "codemode_toggle_calls",
					call_id = card.call_id,
				},
				"codemode-calls-" .. card.call_id
			),
			{
				variant = "ghost",
				selected = card.calls_open,
				accessible_name = accessible_toggle,
			}
		)
	)

	local header_row = ui.style(
		ui.row({
			ui.style(ui.row(left_parts), { spacing = "small", align = "center" }),
			ui.style(ui.row(right_parts), { spacing = "small", align = "center" }),
		}),
		{ justify = "between", align = "center", spacing = "small" }
	)

	local sections: { heiko.Piece } = { header_row }

	if card.calls_open then
		local card_sections: { heiko.Piece } = {}

		if #card.rows > 0 then
			local row_pieces: { heiko.Piece } = {}
			for _, row in card.rows do
				table.insert(row_pieces, render_nested_row(card.call_id, row, nav, children))
			end
			table.insert(card_sections, ui.style(ui.stack(row_pieces), { spacing = "small" }))
		elseif card.source_kind == "malformed" then
			table.insert(
				card_sections,
				ui.style(ui.text("Stored codemode call details are unavailable or malformed."), {
					text = "caption",
					tone = "bad",
				})
			)
		else
			table.insert(card_sections, ui.style(ui.text("No nested calls recorded."), { text = "caption" }))
		end

		if not card.complete then
			table.insert(
				card_sections,
				ui.style(ui.text("More calls were made than the result lists."), { text = "caption" })
			)
		end

		local footer_left: { heiko.Piece } = {}
		if card.elapsed_label ~= nil and card.elapsed_label ~= "" then
			table.insert(footer_left, ui.style(ui.text(card.elapsed_label), { text = "caption" }))
		end
		if card.store_summary ~= nil and card.store_summary ~= "" then
			table.insert(footer_left, ui.style(ui.text(card.store_summary), { text = "caption" }))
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
			if #footer_left > 0 and #footer_right > 0 then
				table.insert(
					card_sections,
					ui.style(
						ui.row({
							ui.style(ui.row(footer_left), { spacing = "small", align = "center" }),
							ui.style(ui.row(footer_right), { spacing = "small", align = "center" }),
						}),
						{ justify = "between", align = "center", spacing = "small" }
					)
				)
			elseif #footer_right > 0 then
				table.insert(
					card_sections,
					ui.style(ui.row(footer_right), { justify = "end", align = "center", spacing = "small" })
				)
			else
				table.insert(
					card_sections,
					ui.style(ui.row(footer_left), { spacing = "small", align = "center" })
				)
			end
		end

		if card.printed_open and #card.printed_lines > 0 then
			local printed_pieces: { heiko.Piece } = {}
			for _, line in card.printed_lines do
				table.insert(printed_pieces, ui.style(ui.text(line), { text = "mono" }))
			end
			table.insert(card_sections, ui.rule())
			table.insert(card_sections, ui.style(ui.stack(printed_pieces), { spacing = "none" }))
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

	return ui.style(ui.stack(sections), { spacing = "small" })
end

local function render(
	view: heiko.CodemodeCard,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece?
	if #view.cards == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, card in view.cards do
		table.insert(items, render_card(card, nav, children))
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	render = render,
	render_card = render_card,
})
