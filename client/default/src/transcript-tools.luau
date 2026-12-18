--!strict

local heiko = require("heiko")
local kit = require("ui-kit")
local ui = heiko.ui
local mcp_contributions = require("mcp-contributions")
local tool_output = require("tool-output")
local tool_artifacts = require("tool-artifacts")
local vcs_cards = require("vcs-cards")
local codemode_card = require("codemode-card")

local function render_fallback(fallback: any): heiko.Piece
	local sections: { heiko.Piece } = {}
	if type(fallback.args) == "string" and #fallback.args > 0 then
		table.insert(sections, ui.style(ui.text("Arguments"), { text = "caption" }))
		table.insert(sections, ui.style(ui.text(fallback.args), { text = "caption" }))
	end
	if type(fallback.output) == "string" and #fallback.output > 0 then
		local heading = if fallback.output_is_error then "Error" else "Output"
		local tone: "neutral" | "bad" = if fallback.output_is_error then "bad" else "neutral"
		table.insert(sections, ui.style(ui.text(heading), { text = "caption", tone = tone }))
		table.insert(sections, ui.style(ui.text(fallback.output), { text = "caption", tone = tone }))
	end
	if type(fallback.error) == "string" and #fallback.error > 0 then
		table.insert(sections, ui.style(ui.text("Error"), { text = "caption", tone = "bad" }))
		table.insert(sections, ui.style(ui.text(fallback.error), { text = "caption", tone = "bad" }))
	end
	return ui.style(ui.stack(sections), { spacing = "small" })
end

local function render_row(
	row: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: any?
): heiko.Piece
	if window ~= nil then
		local state: any = window.state
		local artifacts_view: any = (state and state.tool_artifacts) or window.tool_artifacts
		if artifacts_view ~= nil then
			local edit = tool_artifacts.find_edit(artifacts_view, row.call_id)
			if edit ~= nil then
				return tool_artifacts.render_edit_card(edit, nav, children)
			end
		end
		local vcs_view: any = (state and state.vcs_cards) or window.vcs_cards
		if vcs_view ~= nil then
			local card = vcs_cards.find_card(vcs_view, row.call_id)
			if card ~= nil then
				return vcs_cards.render_card(card, window.viewport.width < 720, nav, children)
			end
		end
		local codemode_view: any = (state and state.codemode_card) or window.codemode_card
		if codemode_view ~= nil and row.tool == "codemode" then
			local card = kit.find_card(codemode_view, row.call_id)
			if card ~= nil then
				return codemode_card.render_card(card, nav, children)
			end
		end
		local output_view: any = (state and state.tool_output) or window.tool_output
		if output_view ~= nil and tool_output.supports_tool(output_view, row.tool) then
			local card = kit.find_card(output_view, row.call_id)
			if card ~= nil then
				return tool_output.render_card(card, nav, children, output_view.page_size)
			end
		end
		local mcp_contrib_view: any = state and state.mcp_contributions
		if mcp_contrib_view ~= nil then
			local card = kit.find_card(mcp_contrib_view, row.call_id)
			if card ~= nil then
				return mcp_contributions.render_card(card, mcp_contrib_view, nav)
			end
		end
	end
	local left_parts: { heiko.Piece } = {}

	local mark_mount: heiko.Piece? = if type(row.mark_slot) == "string" and #row.mark_slot > 0
		then children[row.mark_slot]
		else nil
	if mark_mount ~= nil then
		table.insert(left_parts, mark_mount)
	elseif type(row.mark) == "string" and row.mark ~= "none" and #row.mark > 0 then
		table.insert(left_parts, ui.style(ui.badge(row.mark), { tone = tool_output.tone_for_mark(row.mark) }))
	end

	local has_subject = type(row.subject) == "string" and #row.subject > 0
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
		if has_subject then
			table.insert(left_parts, ui.style(ui.text(row.subject), { text = "body" }))
		end
	else
		table.insert(left_parts, ui.style(ui.text(row.tool), { text = "mono", tone = "info" }))
		if has_subject then
			table.insert(left_parts, ui.style(ui.text(row.subject), { text = "body" }))
		end
	end

	local right_parts: { heiko.Piece } = {}
	local receipt_mount: heiko.Piece? = if type(row.receipt_slot) == "string" and #row.receipt_slot > 0
		then children[row.receipt_slot]
		else nil
	if receipt_mount ~= nil then
		table.insert(right_parts, receipt_mount)
	elseif type(row.receipt) == "string" and #row.receipt > 0 then
		table.insert(right_parts, ui.style(ui.text(row.receipt), { text = "caption" }))
	end

	local action_mount: heiko.Piece? = if type(row.action_slot) == "string" and #row.action_slot > 0
		then children[row.action_slot]
		else nil
	if action_mount ~= nil then
		table.insert(right_parts, action_mount)
	end

	-- The left side takes the width that is left and shrinks, so the receipt
	-- and the controls stay at the right edge inside a narrow window.
	local header_row = if #right_parts > 0
		then ui.style(
			ui.row({
				ui.style(ui.row(left_parts), { spacing = "small", align = "center", grow = true }),
				ui.style(ui.row(right_parts), { spacing = "small", align = "center" }),
			}),
			{ align = "center", spacing = "small" }
		)
		else ui.style(ui.row(left_parts), { spacing = "small", align = "center" })

	local sections: { heiko.Piece } = { header_row }

	if #row.badge_slots > 0 then
		local badges: { heiko.Piece } = {}
		for _, slot in row.badge_slots do
			local mount = children[slot]
			if mount ~= nil then
				table.insert(badges, mount)
			end
		end
		if #badges > 0 then
			table.insert(sections, ui.style(ui.row(badges), { spacing = "small", align = "center" }))
		end
	end

	if #row.stat_slots > 0 then
		local stats: { heiko.Piece } = {}
		for _, slot in row.stat_slots do
			local mount = children[slot]
			if mount ~= nil then
				table.insert(stats, mount)
			end
		end
		if #stats > 0 then
			table.insert(sections, ui.style(ui.row(stats), { spacing = "small", align = "center" }))
		end
	end

	if row.expanded then
		local body_mount: heiko.Piece? = if type(row.body_slot) == "string" and #row.body_slot > 0
			then children[row.body_slot]
			else nil
		if body_mount ~= nil then
			table.insert(sections, body_mount)
		elseif row.fallback ~= nil then
			table.insert(sections, render_fallback(row.fallback))
		end
	end

	if #row.card_body_slots > 0 then
		for _, slot in row.card_body_slots do
			local mount = children[slot]
			if mount ~= nil then
				table.insert(sections, mount)
			end
		end
	end

	return ui.style(ui.stack(sections), { spacing = "none" })
end

local function find_row(tools: any?, call_id: string): any?
	if tools == nil then
		return nil
	end
	for _, row in tools.rows do
		if row.call_id == call_id then
			return row
		end
	end
	return nil
end

local function render(
	tools_arg: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: any?
): heiko.Piece
	local tools = if window and window.state and window.state.transcript_tools ~= nil
		then window.state.transcript_tools
		else tools_arg
	local items: { heiko.Piece } = {}
	for _, row in tools.rows do
		table.insert(items, render_row(row, nav, children, window))
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({
	render = render,
	render_row = render_row,
	find_row = find_row,
})
