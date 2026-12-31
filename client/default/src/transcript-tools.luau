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
	has_body: boolean, always_open: boolean, body_slot: string?,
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
	local toggle: { label: string, action: heiko.Action, key: string }? = nil
	if row.has_body and not row.always_open then
		toggle = {
			label = if #row.subject > 0 then row.tool .. " " .. row.subject else row.tool,
			action = { kind = "transcript_toggle_tool", call_id = row.call_id },
			key = "tool-toggle-" .. row.call_id,
		}
	end
	local action = if row.action_slot then children[row.action_slot] else nil
	local sections: { heiko.Piece } = {
		kit.tool_line({
			tool = row.tool, subject = row.subject, receipt = row.receipt, toggle = toggle,
			actions = if action then { action } else nil,
		}),
	}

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

-- What the mark of a step says. A command that ended badly says so on its
-- card, and the call that started it still went well.
local function mark_of(row: ToolRow, window: heiko.Window): string
	local state = window.state
	if row.mark ~= "none" then return row.mark end
	local output: tool_output.View? = state.tool_output
	local card = kit.find_card(output and output.cards, row.call_id)
	if card then return card.mark end
	local codemode: codemode_card.View? = state.codemode_card
	local script = kit.find_card(codemode and codemode.cards, row.call_id)
	return if script and kit.non_empty(script.failed) then "failing" else "none"
end

local function render_row(
	row: ToolRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: heiko.Window
): heiko.Piece
	local parts = { render_card(row, nav, children, window) }
	if row.changed ~= nil then
		local links: { heiko.Piece } = {}
		for _, link in row.changed do
			table.insert(links, kit.button(link.title, kit.dispatch({
				kind = "agent_show_change", run = link.run, call = link.call, record = link.record,
			}), "changed-" .. link.call .. "-" .. link.title, "secondary"))
		end
		table.insert(parts, kit.row(links, "small", "center"))
	end
	local mark = mark_of(row, window)
	local surface: "step" | "step_now" | "step_bad" = if mark == "failing" then "step_bad"
		elseif mark == "working" or mark == "asks" then "step_now"
		else "step"
	return ui.style({ piece = "stack", key = "tool-" .. row.call_id, children = parts }, {
		surface = surface, spacing = "small",
		reveal = if row.shown ~= nil then "step-" .. row.call_id .. "-" .. tostring(row.shown) else nil,
	})
end

return table.freeze({ render_row = render_row })
