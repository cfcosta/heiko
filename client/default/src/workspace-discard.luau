--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render(
	_discard: any,
	window: heiko.Window,
	_nav: heiko.Navigation?,
	_children: heiko.RootChildren?
): heiko.Piece
	local state = (window :: any).state
	local discard = if state then state.workspace_discard else nil
	if discard == nil then
		return ui.stack({})
	end

	local sections: { heiko.Piece } = {}
	local notice = kit.non_empty(discard.notice)
	if notice then
		table.insert(sections, ui.style(ui.text(notice), { tone = "warn" }))
	end

	if discard.phase == "confirming" then
		local prompt = kit.non_empty(discard.prompt) or "Discard workspace changes?"
		local scope_items: { heiko.Piece } = { ui.style(ui.text(prompt), { tone = "bad" }) }

		local multi_repo = #discard.repos > 1
		for _, file in discard.files do
			local letter = if file.kind == "added" then "A" elseif file.kind == "removed" then "D" else "M"
			local display_path: string = if multi_repo and file.repo ~= ""
				then tostring(file.repo) .. "/" .. tostring(file.path)
				else tostring(file.path)
			table.insert(
				scope_items,
				kit.caption(string.format("%s %s (+%d -%d)", letter, display_path, file.added :: number, file.removed :: number))
			)
		end

		if discard.user_commits_above_megamerge > 0 then
			local saved_count: number = discard.user_commits_above_megamerge
			local noun = if saved_count == 1 then "change" else "changes"
			table.insert(
				scope_items,
				kit.caption(string.format("%d saved %s above integrated workspace", saved_count, noun))
			)
		end

		local confirm_actions: { heiko.Piece } = {
			ui.style(
				ui.button(
					"Discard",
					dispatch({
						kind = "workspace_discard_confirm",
						project = discard.project,
						snapshot_revision = discard.snapshot_revision,
					}),
					"ws-btn-confirm-discard"
				),
				{ variant = "danger", accessible_name = "Confirm discard" }
			),
			ui.style(
				ui.button(
					"Cancel",
					dispatch({
						kind = "workspace_discard_cancel",
						project = discard.project,
						snapshot_revision = discard.snapshot_revision,
					}),
					"ws-btn-cancel-discard"
				),
				{ accessible_name = "Cancel discard" }
			),
		}
		table.insert(scope_items, kit.action_row(confirm_actions))
		table.insert(sections, kit.stack(scope_items, "small"))
	else
		if discard.can_offer then
			table.insert(
				sections,
				ui.style(
					ui.button(
						"Discard",
						dispatch({
							kind = "workspace_discard_offer",
							project = discard.project,
							snapshot_revision = discard.snapshot_revision,
						}),
						"ws-btn-discard"
					),
					{ tone = "bad" }
				)
			)
		else
			table.insert(sections, kit.caption("Discard"))
		end
	end

	return kit.stack(sections, "small")
end

return table.freeze({ render = render })
