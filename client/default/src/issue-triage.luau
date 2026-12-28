--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

local function proposal_card(proposal: any): heiko.Piece
	local items: { heiko.Piece } = {}
	if kit.non_empty(proposal.title) then
		table.insert(items, kit.body(proposal.title))
	end
	if kit.non_empty(proposal.line) then
		table.insert(items, kit.caption(proposal.line))
	end
	local function answer(label: string, choice: string): heiko.Piece
		local command = kit.dispatch({
			kind = "issue_triage_answer",
			revision = proposal.revision,
			choice = choice,
		})
		return ui.style(
			ui.button(label, command, "move-" .. choice .. "-" .. proposal.id),
			{ accessible_name = label, variant = if choice == "confirm" then "primary" else "secondary" }
		)
	end
	table.insert(items, ui.style(ui.row({
		answer(proposal.confirm_label, "confirm"),
		answer(proposal.refuse_label, "refuse"),
	}), { spacing = "small", align = "center" }))
	return kit.stack(items, "small")
end

local function render(
	legacy_triage: any,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state: any = (window :: any).state
	local triage: any = if state ~= nil and state.issue_triage ~= nil then state.issue_triage else legacy_triage
	local sections: { heiko.Piece } = {}

	local priority_items: { heiko.Piece } = {}
	for _, level in triage.priorities do
		local active = triage.priority == level
		if triage.can_edit_priority and not active then
			table.insert(
				priority_items,
				ui.style(
					ui.button(
						level,
						kit.dispatch({
							kind = "issue_triage_set_priority",
							project = triage.project,
							issue = triage.issue,
							priority = level,
						}),
						"issue-priority-" .. level
					),
					{ accessible_name = "Priority " .. level, variant = "pill", selected = active }
				)
			)
		else
			table.insert(priority_items, ui.badge(level, false))
		end
	end

	local move_items: { heiko.Piece } = {}
	for _, mv in triage.moves do
		table.insert(
			move_items,
			ui.style(
				ui.button(
					mv.label,
					kit.dispatch({
						kind = "issue_triage_move",
						project = triage.project,
						issue = triage.issue,
						to = mv.to,
					}),
					"issue-triage-" .. triage.issue .. "-" .. mv.to
				),
				{ accessible_name = mv.label, variant = "secondary" }
			)
		)
	end

	if #priority_items > 0 then
		table.insert(sections, ui.style(ui.row(priority_items), { spacing = "small", align = "center" }))
	end
	if #move_items > 0 then
		table.insert(sections, ui.style(ui.row(move_items), { spacing = "small", align = "center" }))
	end

	if triage.has_reason_slot then
		local reason_slot = children["native/issue-triage-reason"]
		if reason_slot ~= nil then
			table.insert(sections, reason_slot)
		end
	end

	if type(triage.feedback) == "table" and kit.non_empty(triage.feedback.message) then
		table.insert(
			sections,
			kit.caption(triage.feedback.message, triage.feedback.tone)
		)
	end

	for _, proposal in triage.proposals do
		table.insert(sections, proposal_card(proposal))
	end

	return kit.stack(sections, "small")
end

return table.freeze({ render = render, proposal_card = proposal_card })
