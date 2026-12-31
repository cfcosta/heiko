--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

export type Target = { owner: string, id: string }
export type Proposal = {
	id: string,
	title: string,
	line: string,
	confirm_label: string,
	refuse_label: string,
	revision: string,
}
export type View = {
	target: Target,
	priority: string,
	can_edit_priority: boolean,
	priorities: { string },
	moves: { { to: string, label: string, needs_reason: boolean, revision: string } },
	proposals: { Proposal },
	reason_input: string?,
	feedback: { tone: "info" | "good" | "bad", message: string }?,
}

local function proposal_card(proposal: Proposal): heiko.Piece
	local items: { heiko.Piece } = {}
	if kit.non_empty(proposal.title) then
		table.insert(items, kit.body(proposal.title))
	end
	if kit.non_empty(proposal.line) then
		table.insert(items, kit.caption(proposal.line))
	end
	local function answer(label: string, choice: "confirm" | "refuse"): heiko.Piece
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
	table.insert(
		items,
		ui.style(
			ui.row({
				answer(proposal.confirm_label, "confirm"),
				answer(proposal.refuse_label, "refuse"),
			}),
			{ spacing = "small", align = "center" }
		)
	)
	return kit.stack(items, "small")
end

local function render(triage: View, children: heiko.RootChildren): heiko.Piece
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
							target = triage.target,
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
						target = triage.target,
						revision = mv.revision,
					}),
					"issue-triage-" .. triage.target.id .. "-" .. mv.to
				),
				{ accessible_name = mv.label, variant = "secondary" }
			)
		)
	end

	if #priority_items > 0 then
		table.insert(sections, kit.stack({ kit.caption("Priority"), kit.action_row(priority_items) }, "small"))
	end
	if #move_items > 0 then
		local move: { heiko.Piece } = { kit.caption("Move"), kit.action_row(move_items) }
		local reason_slot = if triage.reason_input ~= nil then children["native/issue-triage-reason"] else nil
		if reason_slot ~= nil then
			table.insert(move, reason_slot)
		end
		table.insert(sections, kit.stack(move, "small"))
	end

	if triage.feedback and kit.non_empty(triage.feedback.message) then
		table.insert(sections, kit.caption(triage.feedback.message, triage.feedback.tone))
	end

	for _, proposal in triage.proposals do
		table.insert(sections, proposal_card(proposal))
	end

	return kit.stack(sections, "large")
end

return table.freeze({ render = render, proposal_card = proposal_card })
