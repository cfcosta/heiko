--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type NoticeFields = {
	agent_name: string,
	agent: string,
	notice_id: string,
	delivery: { state: "ready" | "pending" } | { state: "failed", error: string },
}
type Notice = (NoticeFields & { kind: "note", text: string })
	| (NoticeFields & { kind: "repository", repo: string, clone_required: boolean })
	| (NoticeFields & { kind: "choices", text: string, choices: { string } })
	| (NoticeFields & { kind: "free_text", text: string, can_submit: boolean })

export type View = { Notice }

local function answer_slot(agent: string, notice_id: string): string
	return "native/agent-notice-answer/" .. agent .. "/" .. notice_id
end

local function render_notice_controls(
	row: Notice,
	compact: boolean,
	children: heiko.RootChildren
): { heiko.Piece }
	local pending = row.delivery.state == "pending"
	if pending and row.kind ~= "free_text" then
		local message = if row.kind == "repository" then "Saving decision…"
			elseif row.kind == "note" then "Dismissing..." else "Sending answer..."
		return { kit.caption(message, "info") }
	end
	if row.kind == "repository" then
		local function decide(label: string, decision: "allow" | "decline"): heiko.Piece
			return kit.button(label, {
				kind = "agents_notices_repository",
				agent = row.agent,
				notice_id = row.notice_id,
				decision = decision,
			}, "agent-repository-" .. decision .. "-" .. row.agent .. "-" .. row.notice_id,
				if decision == "allow" then "primary" else "secondary")
		end
		return {
			decide(if row.clone_required then "Clone and allow" else "Allow local changes", "allow"),
			decide("Decline", "decline"),
		}
	end

	if row.kind == "note" then
		return { ui.button("Dismiss", {
			kind = "agents_notices_dismiss",
			agent = row.agent,
			notice_id = row.notice_id,
		}, "agent-notice-dismiss-" .. row.agent .. "-" .. row.notice_id) }
	end

	if row.kind == "choices" then
		local buttons: { heiko.Piece } = {}
		for idx, choice in row.choices do
			local btn = ui.button(choice, {
				kind = "agents_notices_choose",
				agent = row.agent,
				notice_id = row.notice_id,
				answer = choice,
			}, "agent-notice-choice-" .. row.agent .. "-" .. row.notice_id .. "-" .. tostring(idx))
			if idx == 1 then
				btn = ui.style(btn, { tone = "info" })
			end
			table.insert(buttons, btn)
		end
		return { kit.actions(buttons, compact or #buttons > 3) }
	end

	-- Free-text question: mount trusted native input slot keyed by (agent, notice_id).
	local slot = children[answer_slot(row.agent, row.notice_id)]
	local field_row: { heiko.Piece } = {}
	if slot then
		table.insert(field_row, slot)
	end

	if pending then
		table.insert(field_row, kit.caption("Sending answer...", "info"))
	elseif row.can_submit then
		table.insert(
			field_row,
			ui.style(
				ui.button("Answer", {
					kind = "agents_notices_submit",
					agent = row.agent,
					notice_id = row.notice_id,
				}, "agent-notice-answer-" .. row.agent .. "-" .. row.notice_id),
				{ tone = "info" }
			)
		)
	end

	return if #field_row > 0 then { kit.actions(field_row, compact) } else {}
end

local function render_notice(row: Notice, compact: boolean, children: heiko.RootChildren): heiko.Piece
	local kind_label = if row.kind == "note" then "says" else "asks"
	local kind_tone: "neutral" | "info" = if row.kind == "note" then "neutral" else "info"

	local head = ui.style(
		ui.row({
			kit.body(row.agent_name, kind_tone),
			ui.badge(kind_label, row.kind ~= "note"),
		}),
		{ spacing = "small" }
	)

	local body_items: { heiko.Piece } = { head }
	if row.kind == "repository" then
		table.insert(body_items, kit.heading(row.repo))
		table.insert(body_items, ui.text(if row.clone_required
			then "Can I clone this repository and make local changes?"
			else "Can I make local changes here?"))
		table.insert(body_items, kit.caption("Access lasts until you turn it off in Agent settings. GitHub permissions stay the same."))
	else
		table.insert(body_items, ui.text(row.text))
	end

	local delivery = row.delivery
	if delivery.state == "failed" then
		table.insert(body_items, kit.caption(delivery.error, "bad"))
	end

	local controls = render_notice_controls(row, compact, children)
	if row.kind == "repository" then
		table.insert(body_items, kit.actions(controls, compact))
		return kit.card(body_items, "small")
	end
	if compact then
		for _, control in controls do
			table.insert(body_items, control)
		end
		return kit.stack(body_items, "small")
	end

	local right = kit.stack(controls, "small")
	return ui.style(
		ui.row({
			kit.stack(body_items, "none"),
			right,
		}),
		{ spacing = "normal" }
	)
end

local function render(
	data: View,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren,
	narrow: boolean?
): heiko.Piece
	local compact = narrow == true or window.viewport.width < 720
	local sections = {
		kit.row({ kit.heading("Needs you"), ui.badge(tostring(#data), true) }, "small"),
	}
	for _, row in data do
		table.insert(sections, render_notice(row, compact, children))
	end

	return ui.style(ui.stack(sections), { spacing = "small", max_width = 560 })
end

return table.freeze({ render = render })
