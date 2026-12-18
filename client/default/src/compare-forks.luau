--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function render_branch_card(card: any, compact: boolean): heiko.Piece
	local role_label = if card.role == "main" then "Main" else "Fork"
	local meta_parts: { heiko.Piece } = {}
	if type(card.model) == "string" and #card.model > 0 then
		table.insert(meta_parts, ui.badge(card.model, false))
	end
	if type(card.turn_summary) == "string" and #card.turn_summary > 0 then
		table.insert(meta_parts, kit.caption(card.turn_summary))
	end

	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				ui.badge(role_label, card.role ~= "main"),
				ui.style(ui.text(card.status), { text = "caption" }),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		),
		ui.style(ui.text(card.title), { text = "heading" }),
	}
	if #meta_parts > 0 then
		table.insert(
			items,
			if compact
				then ui.style(ui.stack(meta_parts), { spacing = "small" })
				else ui.style(ui.row(meta_parts), { spacing = "small", align = "center" })
		)
	end
	if type(card.diff_summary) == "string" and #card.diff_summary > 0 then
		table.insert(items, ui.style(ui.text(card.diff_summary), { text = "mono" }))
	end

	-- Side by side the two cards share the row; stacked on a phone each
	-- takes the full width (a growing card in a stack collapses instead).
	if compact then
		return ui.style(ui.stack(items), { surface = "card", spacing = "small" })
	end
	return ui.style(ui.stack(items), { surface = "card", spacing = "small", grow = true })
end

local function render(
	view_arg: any,
	window: any,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren
): heiko.Piece
	local state = window.state
	local view = if state and state.compare_forks ~= nil then state.compare_forks else view_arg
	local viewport_width = if state and state.viewport then state.viewport.width else window.viewport.width
	local compact = viewport_width < 720

	local header_left = ui.style(
		ui.row({
			ui.style(ui.text("Compare"), { text = "heading" }),
		}),
		{ spacing = "small", align = "center" }
	)
	local header: heiko.Piece = if view.can_back
		then ui.style(
			ui.row({
				header_left,
				ui.style(ui.button("Back", { kind = "compare_back" }, "compare-back"), { variant = "ghost" }),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		)
		else header_left

	local compare_title = string.format("%s and %s", view.main_card.title, view.fork_card.title)
	local main_card = render_branch_card(view.main_card, compact)
	local fork_card = render_branch_card(view.fork_card, compact)
	local cards_section = if compact
		then ui.style(ui.stack({ main_card, fork_card }), { spacing = "normal" })
		else ui.style(ui.row({ main_card, fork_card }), { spacing = "normal", align = "start" })

	local body_items: { heiko.Piece } = {
		ui.style(ui.text(compare_title), { text = "title" }),
		cards_section,
	}

	if view.pending_confirm ~= nil then
		local confirm_btn = ui.style(
			ui.button(
				"Confirm drop fork",
				{ kind = "compare_confirm_drop_fork", main_id = view.main_id, fork_id = view.fork_id },
				"compare-confirm-drop-fork"
			),
			{ variant = "danger" }
		)
		local cancel_btn = ui.style(
			ui.button("Cancel drop", { kind = "compare_cancel_drop" }, "compare-cancel-drop"),
			{ variant = "ghost" }
		)
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.style(ui.text("Drop fork branch? Main branch will remain untouched."), { tone = "bad" }),
					if compact
						then ui.style(ui.stack({ confirm_btn, cancel_btn }), { spacing = "small" })
						else ui.style(ui.row({ confirm_btn, cancel_btn }), { spacing = "small", align = "center" }),
				}),
				{ surface = "card", spacing = "small" }
			)
		)
	else
		local decision_buttons: { heiko.Piece } = {
			ui.style(
				ui.button("Keep main", { kind = "compare_keep_main", main_id = view.main_id, fork_id = view.fork_id }, "compare-keep-main"),
				{ variant = "secondary" }
			),
			ui.style(
				ui.button("Keep fork", { kind = "compare_keep_fork", main_id = view.main_id, fork_id = view.fork_id }, "compare-keep-fork"),
				{ variant = "primary" }
			),
			ui.style(
				ui.button("Drop fork", { kind = "compare_request_drop_fork", main_id = view.main_id, fork_id = view.fork_id }, "compare-drop-fork"),
				{ variant = "danger" }
			),
		}
		table.insert(
			body_items,
			if compact
				then ui.style(ui.stack(decision_buttons), { spacing = "small" })
				else ui.style(ui.row(decision_buttons), { spacing = "small", align = "center" })
		)
	end

	local diff_state = view.diff_state
	if diff_state.kind == "unavailable" then
		table.insert(body_items, ui.style(ui.text("Diff unavailable: " .. diff_state.reason), { tone = "bad" }))
	elseif diff_state.kind == "ready" and #diff_state.between > 0 then
		local diff_rows: { heiko.Piece } = {
			ui.style(ui.text("Changes between fork and main"), { text = "caption" }),
		}
		for _, file in diff_state.between do
			local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
			local tone: "good" | "bad" | "info" = if file.kind == "added"
				then "good"
				elseif file.kind == "removed" then "bad"
				else "info"
			local stat = string.format("+%d -%d", file.added, file.removed)
			local kind = ui.style(ui.text(letter), { text = "mono", tone = tone })
			local counts = ui.style(ui.text(stat), { text = "mono" })
			if compact then
				-- A path has no place to break: on a phone it takes a
				-- line of its own, under its kind and counts.
				table.insert(
					diff_rows,
					ui.style(
						ui.stack({
							ui.style(ui.row({ kind, counts }), { align = "center", spacing = "small" }),
							ui.style(ui.text(file.path), { text = "mono" }),
						}),
						{ surface = "inset", spacing = "none" }
					)
				)
			else
				table.insert(
					diff_rows,
					ui.style(
						ui.row({
							kind,
							-- The path takes what is left of the line, so
							-- the counts stay inside the row.
							ui.style(ui.text(file.path), { text = "mono", grow = true }),
							counts,
						}),
						{ surface = "inset", align = "center", spacing = "small" }
					)
				)
			end
		end
		table.insert(body_items, ui.style(ui.stack(diff_rows), { surface = "panel", spacing = "small" }))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal", max_width = 960 }))
end

return table.freeze({ render = render })
