--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function status_tone(status: heiko.CodemodeNestedStatus): "neutral" | "good" | "warn" | "bad" | "info"
	if status == "running" then
		return "info"
	elseif status == "ok" then
		return "good"
	elseif status == "error" then
		return "bad"
	end
	return "warn"
end

local function render_nested_row(
	call_id: string,
	row: heiko.CodemodeNestedCallRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		ui.style(ui.badge(row.status), { tone = status_tone(row.status) }),
	}

	local title = if row.args_preview ~= "" then row.name .. " " .. row.args_preview else row.name
	table.insert(
		header_parts,
		ui.style(
			ui.button(
				title,
				nav.codemode_card({
					kind = "toggle_nested",
					call_id = call_id,
					inner_id = row.inner_id,
				}),
				"codemode-nested-" .. row.scoped_key
			),
			{ selected = row.expanded, accessible_name = title }
		)
	)

	if row.ms ~= nil then
		table.insert(header_parts, ui.style(ui.text(tostring(row.ms) .. " ms"), { text = "caption" }))
	end
	if row.cost_label ~= nil and row.cost_label ~= "" then
		table.insert(header_parts, ui.style(ui.text(row.cost_label), { text = "caption" }))
	end
	if row.usage_uncertain then
		table.insert(header_parts, ui.style(ui.text("final usage unknown"), { text = "caption", tone = "warn" }))
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small", align = "center" }),
	}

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
				table.insert(detail_items, ui.style(ui.text(row.args_preview), { text = "caption" }))
			end
			if row.error ~= nil and row.error ~= "" then
				table.insert(detail_items, ui.style(ui.text(row.error), { text = "caption", tone = "bad" }))
			end
			table.insert(sections, ui.style(ui.stack(detail_items), { spacing = "none" }))
		end
	end

	return ui.style(ui.stack(sections), { spacing = "none" })
end

local function render_card(
	card: heiko.CodemodeCallCard,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local header_parts: { heiko.Piece } = {}

	if card.source_kind == "malformed" then
		table.insert(header_parts, ui.style(ui.badge("malformed"), { tone = "bad" }))
	end

	local title = if card.subject ~= "" then "codemode " .. card.subject else "codemode"
	table.insert(
		header_parts,
		ui.style(
			ui.button(
				title,
				nav.codemode_card({
					kind = "toggle_calls",
					call_id = card.call_id,
				}),
				"codemode-calls-" .. card.call_id
			),
			{ selected = card.calls_open, accessible_name = title }
		)
	)

	if #card.receipt > 0 then
		local parts: { string } = {}
		for _, item in card.receipt do
			table.insert(parts, item)
		end
		table.insert(
			header_parts,
			ui.style(ui.text(table.concat(parts, " · ")), { text = "caption" })
		)
	end

	if card.failed ~= nil and card.failed ~= "" then
		table.insert(header_parts, ui.style(ui.text(card.failed), { text = "caption", tone = "bad" }))
	end

	if card.elapsed_label ~= nil and card.elapsed_label ~= "" then
		table.insert(header_parts, ui.style(ui.text(card.elapsed_label), { text = "caption" }))
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small", align = "center" }),
	}

	if card.calls_open then
		if #card.rows > 0 then
			local row_pieces: { heiko.Piece } = {}
			for _, row in card.rows do
				table.insert(row_pieces, render_nested_row(card.call_id, row, nav, children))
			end
			table.insert(sections, ui.style(ui.stack(row_pieces), { spacing = "small" }))
		elseif card.source_kind == "malformed" then
			table.insert(
				sections,
				ui.style(ui.text("Stored codemode call details are unavailable or malformed."), {
					text = "caption",
					tone = "bad",
				})
			)
		else
			table.insert(sections, ui.style(ui.text("No nested calls recorded."), { text = "caption" }))
		end

		if not card.complete then
			table.insert(
				sections,
				ui.style(ui.text("More calls were made than the result lists."), { text = "caption" })
			)
		end

		if card.store_summary ~= nil and card.store_summary ~= "" then
			table.insert(sections, ui.style(ui.text(card.store_summary), { text = "caption" }))
		end

		local foot_buttons: { heiko.Piece } = {}
		if card.has_printed then
			local label = if card.printed_open then "Hide what it printed" else "Show what it printed"
			table.insert(
				foot_buttons,
				ui.style(
					ui.button(
						label,
						nav.codemode_card({
							kind = "toggle_printed",
							call_id = card.call_id,
						}),
						"codemode-printed-" .. card.call_id
					),
					{ selected = card.printed_open, accessible_name = label }
				)
			)
		end
		if card.has_script then
			local label = if card.code_open then "Hide the script" else "Show the script"
			table.insert(
				foot_buttons,
				ui.style(
					ui.button(
						label,
						nav.codemode_card({
							kind = "toggle_script",
							call_id = card.call_id,
						}),
						"codemode-script-" .. card.call_id
					),
					{ selected = card.code_open, accessible_name = label }
				)
			)
		end
		if #foot_buttons > 0 then
			table.insert(sections, ui.style(ui.row(foot_buttons), { spacing = "small", align = "center" }))
		end

		if card.printed_open and #card.printed_lines > 0 then
			local printed_pieces: { heiko.Piece } = {}
			for _, line in card.printed_lines do
				table.insert(printed_pieces, ui.style(ui.text(line), { text = "caption" }))
			end
			table.insert(sections, ui.style(ui.stack(printed_pieces), { spacing = "none" }))
		end

		if card.code_open and card.script_text ~= nil and card.script_text ~= "" then
			table.insert(sections, ui.style(ui.text(card.script_text), { text = "caption" }))
		end
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

local function find_card(view: heiko.CodemodeCard?, call_id: string): heiko.CodemodeCallCard?
	if view == nil then
		return nil
	end
	for _, card in view.cards do
		if card.call_id == call_id then
			return card
		end
	end
	return nil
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
	find_card = find_card,
})
