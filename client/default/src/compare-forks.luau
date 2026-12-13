--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_branch_card(card: heiko.CompareBranchCard, compact: boolean): heiko.Piece
	local role_label = if card.role == "main" then "Main" else "Fork"
	local header_row = ui.style(
		ui.row({
			ui.style(ui.text(role_label), { text = "caption" }),
			ui.style(ui.text(card.status), { text = "caption" }),
		}),
		{ spacing = "small" }
	)

	local meta_parts: { heiko.Piece } = {}
	if card.model ~= "" then
		table.insert(meta_parts, ui.style(ui.text(card.model), { text = "caption" }))
	end
	if card.turn_summary ~= "" then
		table.insert(meta_parts, ui.style(ui.text(card.turn_summary), { text = "caption" }))
	end

	local items: { heiko.Piece } = {
		header_row,
		ui.style(ui.text(card.title), { text = "heading" }),
	}
	if #meta_parts > 0 then
		if compact then
			table.insert(items, ui.style(ui.stack(meta_parts), { spacing = "none" }))
		else
			table.insert(items, ui.style(ui.row(meta_parts), { spacing = "small" }))
		end
	end
	if card.diff_summary ~= "" then
		table.insert(items, ui.text(card.diff_summary))
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	view: heiko.CompareForks,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Compare"), { text = "heading" }),
	}
	if view.can_back then
		table.insert(
			header_items,
			ui.button(
				"Back",
				nav.compare_forks({
					kind = "back",
					main_id = view.main_id,
					fork_id = view.fork_id,
					revision = view.revision,
				}),
				"compare-back"
			)
		)
	end
	local header = if compact
		then ui.style(ui.stack(header_items), { spacing = "small" })
		else ui.style(ui.row(header_items), { spacing = "small" })

	local main_card = render_branch_card(view.main_card, compact)
	local fork_card = render_branch_card(view.fork_card, compact)
	local cards_section = if compact
		then ui.style(ui.stack({ main_card, fork_card }), { spacing = "normal" })
		else ui.style(ui.row({ main_card, fork_card }), { spacing = "normal" })

	local body_items: { heiko.Piece } = {
		cards_section,
	}

	if view.pending_confirm ~= nil then
		local confirm_items: { heiko.Piece } = {
			ui.style(
				ui.text("Drop fork branch? Main branch will remain untouched."),
				{ tone = "bad" }
			),
		}
		local confirm_buttons: { heiko.Piece } = {}
		local confirm_slot = if view.has_confirm_slot then children["native/compare-forks-confirm"] else nil
		if confirm_slot then
			table.insert(confirm_buttons, confirm_slot)
		end
		table.insert(
			confirm_buttons,
			ui.button(
				"Cancel drop",
				nav.compare_forks({
					kind = "cancel_drop",
					main_id = view.main_id,
					fork_id = view.fork_id,
					revision = view.revision,
				}),
				"compare-cancel-drop"
			)
		)
		if compact then
			table.insert(confirm_items, ui.style(ui.stack(confirm_buttons), { spacing = "small" }))
		else
			table.insert(confirm_items, ui.style(ui.row(confirm_buttons), { spacing = "small" }))
		end
		table.insert(body_items, ui.style(ui.stack(confirm_items), { spacing = "small" }))
	else
		local decision_buttons: { heiko.Piece } = {
			ui.button(
				"Keep main",
				nav.compare_forks({
					kind = "keep_main",
					main_id = view.main_id,
					fork_id = view.fork_id,
					revision = view.revision,
				}),
				"compare-keep-main"
			),
			ui.button(
				"Keep fork",
				nav.compare_forks({
					kind = "keep_fork",
					main_id = view.main_id,
					fork_id = view.fork_id,
					revision = view.revision,
				}),
				"compare-keep-fork"
			),
			ui.style(
				ui.button(
					"Drop fork",
					nav.compare_forks({
						kind = "request_drop_fork",
						main_id = view.main_id,
						fork_id = view.fork_id,
						revision = view.revision,
					}),
					"compare-drop-fork"
				),
				{ tone = "bad" }
			),
		}
		if compact then
			table.insert(body_items, ui.style(ui.stack(decision_buttons), { spacing = "small" }))
		else
			table.insert(body_items, ui.style(ui.row(decision_buttons), { spacing = "small" }))
		end
	end

	local diff_state = view.diff_state
	if diff_state.kind == "unavailable" then
		table.insert(
			body_items,
			ui.style(ui.text("Diff unavailable: " .. diff_state.reason), { tone = "bad" })
		)
	elseif diff_state.kind == "ready" and #diff_state.between > 0 then
		local diff_rows: { heiko.Piece } = {
			ui.style(ui.text("Changes between fork and main"), { text = "caption" }),
		}
		for _, file in diff_state.between do
			local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
			table.insert(
				diff_rows,
				ui.style(
					ui.text(string.format("%s %s (+%d -%d)", letter, file.path, file.added, file.removed)),
					{ text = "caption" }
				)
			)
		end
		table.insert(body_items, ui.style(ui.stack(diff_rows), { spacing = "small" }))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

return table.freeze({ render = render })
