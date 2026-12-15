--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function render_branch_card(card: heiko.CompareBranchCard, compact: boolean): heiko.Piece
	local role_label = if card.role == "main" then "Main" else "Fork"
	local meta_parts: { heiko.Piece } = {}
	if card.model ~= "" then
		table.insert(meta_parts, kit.caption(card.model))
	end
	if card.turn_summary ~= "" then
		table.insert(meta_parts, kit.caption(card.turn_summary))
	end

	local items: { heiko.Piece } = {
		kit.row({ kit.caption(role_label), kit.caption(card.status) }, "small"),
		kit.heading(card.title),
	}
	if #meta_parts > 0 then
		table.insert(items, if compact then kit.stack(meta_parts, "none") else kit.row(meta_parts, "small"))
	end
	if card.diff_summary ~= "" then
		table.insert(items, ui.text(card.diff_summary))
	end

	return kit.stack(items, "small")
end

local function render(
	view: heiko.CompareForks,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local header_items: { heiko.Piece } = { kit.heading("Compare") }
	if view.can_back then
		table.insert(header_items, ui.button("Back", nav.compare_forks({ kind = "back", main_id = view.main_id, fork_id = view.fork_id, revision = view.revision }), "compare-back"))
	end
	local header = if compact then kit.stack(header_items, "small") else kit.row(header_items, "small")

	local main_card = render_branch_card(view.main_card, compact)
	local fork_card = render_branch_card(view.fork_card, compact)
	local cards_section = if compact
		then kit.stack({ main_card, fork_card }, "normal")
		else kit.row({ main_card, fork_card }, "normal")

	local body_items: { heiko.Piece } = { cards_section }

	if view.pending_confirm ~= nil then
		local confirm_btn = kit.button(
			"Confirm drop fork",
			nav.compare_forks({ kind = "confirm_drop_fork", main_id = view.main_id, fork_id = view.fork_id, revision = view.revision }),
			"compare-confirm-drop-fork",
			"danger"
		)
		local cancel_btn = kit.button(
			"Cancel drop",
			nav.compare_forks({ kind = "cancel_drop", main_id = view.main_id, fork_id = view.fork_id, revision = view.revision }),
			"compare-cancel-drop"
		)
		table.insert(body_items, kit.stack({
			ui.style(ui.text("Drop fork branch? Main branch will remain untouched."), { tone = "bad" }),
			if compact then kit.stack({ confirm_btn, cancel_btn }, "small") else kit.action_row({ confirm_btn, cancel_btn }),
		}, "small"))
	else
		local decision_buttons: { heiko.Piece } = {
			ui.button("Keep main", nav.compare_forks({ kind = "keep_main", main_id = view.main_id, fork_id = view.fork_id, revision = view.revision }), "compare-keep-main"),
			ui.button("Keep fork", nav.compare_forks({ kind = "keep_fork", main_id = view.main_id, fork_id = view.fork_id, revision = view.revision }), "compare-keep-fork"),
			ui.style(ui.button("Drop fork", nav.compare_forks({ kind = "request_drop_fork", main_id = view.main_id, fork_id = view.fork_id, revision = view.revision }), "compare-drop-fork"), { tone = "bad" }),
		}
		table.insert(body_items, if compact then kit.stack(decision_buttons, "small") else kit.row(decision_buttons, "small"))
	end

	local diff_state = view.diff_state
	if diff_state.kind == "unavailable" then
		table.insert(body_items, ui.style(ui.text("Diff unavailable: " .. diff_state.reason), { tone = "bad" }))
	elseif diff_state.kind == "ready" and #diff_state.between > 0 then
		local diff_rows: { heiko.Piece } = { kit.caption("Changes between fork and main") }
		for _, file in diff_state.between do
			local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
			table.insert(diff_rows, kit.caption(string.format("%s %s (+%d -%d)", letter, file.path, file.added, file.removed)))
		end
		table.insert(body_items, kit.stack(diff_rows, "small"))
	end

	return ui.with_header(header, kit.stack(body_items, "normal"))
end

return table.freeze({ render = render })
