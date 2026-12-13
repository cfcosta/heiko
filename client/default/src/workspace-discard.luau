--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render(
	discard: heiko.WorkspaceDiscard,
	_window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local sections: { heiko.Piece } = {}

	if discard.notice and discard.notice ~= "" then
		table.insert(sections, ui.style(ui.text(discard.notice), { tone = "warn" }))
	end

	if discard.phase == "confirming" then
		local prompt = discard.prompt or "Discard workspace changes?"
		local scope_items: { heiko.Piece } = {
			ui.style(ui.text(prompt), { tone = "bad" }),
		}

		local multi_repo = #discard.repos > 1
		for _, file in discard.files do
			local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
			local display_path = if multi_repo and file.repo ~= "" then (file.repo .. "/" .. file.path) else file.path
			table.insert(
				scope_items,
				ui.style(
					ui.text(string.format("%s %s (+%d -%d)", letter, display_path, file.added, file.removed)),
					{ text = "caption" }
				)
			)
		end

		if discard.user_commits_above_megamerge > 0 then
			local noun = if discard.user_commits_above_megamerge == 1 then "change" else "changes"
			table.insert(
				scope_items,
				ui.style(
					ui.text(
						string.format(
							"%d saved %s above integrated workspace",
							discard.user_commits_above_megamerge,
							noun
						)
					),
					{ text = "caption" }
				)
			)
		end

		local confirm_actions: { heiko.Piece } = {}
		local confirm_slot = if discard.has_confirm_slot then children["native/workspace-discard-confirm"] else nil
		if confirm_slot then
			table.insert(confirm_actions, confirm_slot)
		end
		table.insert(
			confirm_actions,
			ui.style(
				ui.button(
					"Cancel",
					nav.workspace_discard({
						kind = "cancel",
						project = discard.project,
						snapshot_revision = discard.snapshot_revision,
					}),
					"ws-btn-cancel-discard"
				),
				{ accessible_name = "Cancel discard" }
			)
		)
		table.insert(scope_items, ui.style(ui.row(confirm_actions), { spacing = "small" }))
		table.insert(sections, ui.style(ui.stack(scope_items), { spacing = "small" }))
	else
		if discard.can_offer then
			table.insert(
				sections,
				ui.style(
					ui.button(
						"Discard",
						nav.workspace_discard({
							kind = "offer",
							project = discard.project,
							snapshot_revision = discard.snapshot_revision,
						}),
						"ws-btn-discard"
					),
					{ tone = "bad" }
				)
			)
		else
			table.insert(sections, ui.style(ui.text("Discard"), { text = "caption" }))
		end
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

return table.freeze({ render = render })
