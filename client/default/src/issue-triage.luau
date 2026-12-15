--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function non_empty(value: any): boolean
	return type(value) == "string" and #value > 0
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
						dispatch({
							kind = "issue_triage_set_priority",
							project = triage.project,
							issue = triage.issue,
							priority = level,
						}),
						"issue-priority-" .. level
					),
					{ accessible_name = "Priority " .. level }
				)
			)
		else
			table.insert(priority_items, ui.badge(level, active))
		end
	end

	local move_items: { heiko.Piece } = {}
	for _, mv in triage.moves do
		table.insert(
			move_items,
			ui.style(
				ui.button(
					mv.label,
					dispatch({
						kind = "issue_triage_move",
						project = triage.project,
						issue = triage.issue,
						to = mv.to,
					}),
					"issue-triage-" .. triage.issue .. "-" .. mv.to
				),
				{ accessible_name = mv.label }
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

	if type(triage.feedback) == "table" and non_empty(triage.feedback.message) then
		table.insert(
			sections,
			ui.style(ui.text(triage.feedback.message), { text = "caption", tone = triage.feedback.tone })
		)
	end

	for _, proposal in triage.proposals do
		local card_items: { heiko.Piece } = {}
		if non_empty(proposal.title) then
			table.insert(card_items, ui.style(ui.text(proposal.title), { text = "body" }))
		end
		if non_empty(proposal.line) then
			table.insert(card_items, ui.style(ui.text(proposal.line), { text = "caption" }))
		end
		table.insert(
			card_items,
			ui.style(
				ui.row({
					ui.style(
						ui.button(
							proposal.confirm_label,
							dispatch({
								kind = "issue_triage_confirm_proposal",
								project = proposal.project,
								issue = proposal.issue,
								move_id = proposal.id,
								base = proposal.base_column,
								to = proposal.to,
							}),
							"move-confirm-" .. proposal.id
						),
						{ accessible_name = proposal.confirm_label }
					),
					ui.style(
						ui.button(
							proposal.refuse_label,
							dispatch({
								kind = "issue_triage_refuse_proposal",
								project = proposal.project,
								issue = proposal.issue,
								move_id = proposal.id,
								base = proposal.base_column,
								to = proposal.to,
							}),
							"move-refuse-" .. proposal.id
						),
						{ accessible_name = proposal.refuse_label }
					),
				}),
				{ spacing = "small", align = "center" }
			)
		)
		table.insert(sections, ui.style(ui.stack(card_items), { spacing = "small" }))
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

return table.freeze({ render = render })
