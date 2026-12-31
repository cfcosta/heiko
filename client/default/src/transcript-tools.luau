--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui
local mcp_contributions = require("./mcp-contributions")
local tool_output = require("./tool-output")
local tool_artifacts = require("./tool-artifacts")
local vcs_cards = require("./vcs-cards")
local codemode_card = require("./codemode-card")
local tabs = require("./tabs")

type Fallback = { args: string?, output: string?, output_is_error: boolean, error: string? }
type ChangedLink = { title: string, run: string, call: string, record: number? }
export type ToolRow = {
	kind: "tool", call_id: string, tool: string, subject: string, receipt: string, mark: string, expanded: boolean,
	has_body: boolean, always_open: boolean, mark_slot: string?, receipt_slot: string?, body_slot: string?,
	action_slot: string?, badge_slots: { string }, card_body_slots: { string }, stat_slots: { string },
	fallback: Fallback?,
	-- What the step changed in an app, and how often a record led here.
	changed: { ChangedLink }?,
	shown: number?,
}

local function render_fallback(fallback: Fallback): heiko.Piece
	local sections: { heiko.Piece } = {}
	if type(fallback.args) == "string" and #fallback.args > 0 then
		table.insert(sections, kit.caption("Arguments"))
		table.insert(sections, kit.caption(fallback.args))
	end
	if type(fallback.output) == "string" and #fallback.output > 0 then
		local heading = if fallback.output_is_error then "Error" else "Output"
		local tone: "neutral" | "bad" = if fallback.output_is_error then "bad" else "neutral"
		table.insert(sections, kit.caption(heading, tone))
		table.insert(sections, kit.caption(fallback.output, tone))
	end
	if type(fallback.error) == "string" and #fallback.error > 0 then
		table.insert(sections, kit.caption("Error", "bad"))
		table.insert(sections, kit.caption(fallback.error, "bad"))
	end
	return kit.stack(sections, "small")
end

local function render_card(
	row: ToolRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: heiko.Window
): heiko.Piece
	local state = window.state
	local edit = tool_artifacts.find_edit(state.tool_artifacts, row.call_id)
	if edit then
		return tool_artifacts.render_edit_card(edit, nav, children)
	end
	local vcs_view: vcs_cards.View? = state.vcs_cards
	local vcs = kit.find_card(vcs_view and vcs_view.cards, row.call_id)
	if vcs ~= nil then
		return vcs_cards.render_card(vcs, tabs.narrow(window), children)
	end
	local codemode_view: codemode_card.View? = state.codemode_card
	if codemode_view ~= nil and row.tool == "codemode" then
		local card = kit.find_card(codemode_view.cards, row.call_id)
		if card ~= nil then
			return codemode_card.render_card(card, tabs.narrow(window), children)
		end
	end
	local output_view: tool_output.View? = state.tool_output
	if output_view ~= nil and tool_output.supports_tool(output_view, row.tool) then
		local card = kit.find_card(output_view.cards, row.call_id)
		if card ~= nil then
			return tool_output.render_card(card, nav, children, output_view.page_size)
		end
	end
	local mcp_contrib_view: mcp_contributions.View? = state.mcp_contributions
	if mcp_contrib_view then
		local card = kit.find_card<<mcp_contributions.ToolCard>>(mcp_contrib_view.cards, row.call_id)
		if card then
			return mcp_contributions.render_card(card, mcp_contrib_view, nav)
		end
	end
	local left_parts: { heiko.Piece } = {}

	local mark_mount: heiko.Piece? = if row.mark_slot
		then children[row.mark_slot]
		else nil
	if mark_mount ~= nil then
		table.insert(left_parts, mark_mount)
	elseif row.mark ~= "none" then
		table.insert(left_parts, ui.style(ui.badge(row.mark), { tone = tool_output.tone_for_mark(row.mark) }))
	end

	local has_subject = #row.subject > 0
	local title = if has_subject then row.tool .. " " .. row.subject else row.tool
	if row.has_body and not row.always_open then
		table.insert(
			left_parts,
			ui.style(
				ui.button(
					row.tool,
					{ kind = "transcript_toggle_tool", call_id = row.call_id },
					"tool-toggle-" .. row.call_id
				),
				{
					tone = "info",
					selected = row.expanded,
					accessible_name = title,
					variant = "ghost",
				}
			)
		)
	else
		table.insert(left_parts, kit.mono(row.tool, "info"))
	end
	if has_subject then
		table.insert(left_parts, ui.style(ui.text(row.subject), { text = "body", grow = true }))
	end

	local right_parts: { heiko.Piece } = {}
	local receipt_mount: heiko.Piece? = if row.receipt_slot
		then children[row.receipt_slot]
		else nil
	if receipt_mount ~= nil then
		table.insert(right_parts, receipt_mount)
	elseif #row.receipt > 0 then
		table.insert(right_parts, kit.caption(row.receipt))
	end

	local action_mount: heiko.Piece? = if row.action_slot
		then children[row.action_slot]
		else nil
	if action_mount ~= nil then
		table.insert(right_parts, action_mount)
	end

	local header_row = kit.with_trailing(left_parts, right_parts)
	local sections: { heiko.Piece } = { header_row }

	for _, slots in {row.badge_slots, row.stat_slots} do
		local items: { heiko.Piece } = {}
		for _, slot in slots do
			local mount = children[slot]
			if mount then table.insert(items, mount) end
		end
		if #items > 0 then table.insert(sections, kit.row(items, "small", "center")) end
	end

	if row.expanded then
		local body_mount: heiko.Piece? = if row.body_slot
			then children[row.body_slot]
			else nil
		if body_mount ~= nil then
			table.insert(sections, body_mount)
		elseif row.fallback ~= nil then
			table.insert(sections, render_fallback(row.fallback))
		end
	end

	for _, slot in row.card_body_slots do
		local mount = children[slot]
		if mount then table.insert(sections, mount) end
	end

	return kit.stack(sections, "none")
end

local function render_row(
	row: ToolRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: heiko.Window
): heiko.Piece
	local card = render_card(row, nav, children, window)
	if row.changed ~= nil then
		local links: { heiko.Piece } = {}
		for _, link in row.changed do
			table.insert(links, kit.button(link.title, kit.dispatch({
				kind = "agent_show_change", run = link.run, call = link.call, record = link.record,
			}), "changed-" .. link.call .. "-" .. link.title, "secondary"))
		end
		card = kit.stack({ card, kit.row(links, "small", "center") }, "small")
	end
	if row.shown ~= nil then
		return ui.style(ui.stack({ card }), { reveal = "step-" .. row.call_id .. "-" .. tostring(row.shown) })
	end
	return card
end

return table.freeze({ render_row = render_row })
