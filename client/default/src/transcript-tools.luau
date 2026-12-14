--!strict

local heiko = require("heiko")
local ui = heiko.ui
local mcp_contributions = require("mcp-contributions")
local tool_output = require("tool-output")
local tool_artifacts = require("tool-artifacts")
local vcs_cards = require("vcs-cards")
local codemode_card = require("codemode-card")

local function tone_for_mark(mark: string): "neutral" | "good" | "warn" | "bad" | "info"
	if mark == "failing" then
		return "bad"
	elseif mark == "asks" then
		return "warn"
	elseif mark == "working" then
		return "info"
	end
	return "neutral"
end

local function render_fallback(fallback: heiko.FallbackSummary): heiko.Piece
	local sections: { heiko.Piece } = {}
	if fallback.args ~= nil and fallback.args ~= "" then
		table.insert(sections, ui.style(ui.text("Arguments"), { text = "caption" }))
		table.insert(sections, ui.style(ui.text(fallback.args), { text = "caption" }))
	end
	if fallback.output ~= nil and fallback.output ~= "" then
		local heading = if fallback.output_is_error then "Error" else "Output"
		local tone: "neutral" | "bad" = if fallback.output_is_error then "bad" else "neutral"
		table.insert(sections, ui.style(ui.text(heading), { text = "caption", tone = tone }))
		table.insert(sections, ui.style(ui.text(fallback.output), { text = "caption", tone = tone }))
	end
	if fallback.error ~= nil and fallback.error ~= "" then
		table.insert(sections, ui.style(ui.text("Error"), { text = "caption", tone = "bad" }))
		table.insert(sections, ui.style(ui.text(fallback.error), { text = "caption", tone = "bad" }))
	end
	return ui.style(ui.stack(sections), { spacing = "small" })
end

local function render_row(
	row: heiko.ToolStepRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: heiko.Window?
): heiko.Piece
	if window ~= nil then
		if window.tool_artifacts ~= nil then
			local edit = tool_artifacts.find_edit(window.tool_artifacts, row.call_id)
			if edit ~= nil then
				return tool_artifacts.render_edit_card(edit, nav, children)
			end
		end
		if window.vcs_cards ~= nil then
			local card = vcs_cards.find_card(window.vcs_cards, row.call_id)
			if card ~= nil then
				return vcs_cards.render_card(card, window.viewport.width < 720, nav, children)
			end
		end
		if window.codemode_card ~= nil and row.tool == "codemode" then
			local card = codemode_card.find_card(window.codemode_card, row.call_id)
			if card ~= nil then
				return codemode_card.render_card(card, nav, children)
			end
		end
		if window.tool_output ~= nil and tool_output.supports_tool(row.tool) then
			local card = tool_output.find_card(window.tool_output, row.call_id)
			if card ~= nil then
				return tool_output.render_card(card, nav, children)
			end
		end
		if window.mcp_contributions ~= nil then
			local card = mcp_contributions.find_card(window.mcp_contributions, row.call_id)
			if card ~= nil then
				return mcp_contributions.render_card(card, window.mcp_contributions, nav)
			end
		end
	end
	local header_parts: { heiko.Piece } = {}

	local mark_mount: heiko.Piece? = if row.mark_slot ~= nil then children[row.mark_slot] else nil
	if mark_mount ~= nil then
		table.insert(header_parts, mark_mount)
	elseif row.mark ~= "none" and row.mark ~= "" then
		table.insert(header_parts, ui.style(ui.badge(row.mark), { tone = tone_for_mark(row.mark) }))
	end

	local title = if row.subject ~= "" then row.tool .. " " .. row.subject else row.tool
	if row.has_body and not row.always_open then
		table.insert(
			header_parts,
			ui.style(
				ui.button(
					title,
					nav.transcript_tools({ kind = "toggle_expand", call_id = row.call_id }),
					"tool-toggle-" .. row.call_id
				),
				{ selected = row.expanded, accessible_name = title }
			)
		)
	else
		table.insert(header_parts, ui.style(ui.text(title), { text = "body" }))
	end

	local receipt_mount: heiko.Piece? = if row.receipt_slot ~= nil then children[row.receipt_slot] else nil
	if receipt_mount ~= nil then
		table.insert(header_parts, receipt_mount)
	elseif row.receipt ~= "" then
		table.insert(header_parts, ui.style(ui.text(row.receipt), { text = "caption" }))
	end

	local action_mount: heiko.Piece? = if row.action_slot ~= nil then children[row.action_slot] else nil
	if action_mount ~= nil then
		table.insert(header_parts, action_mount)
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small", align = "center" }),
	}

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
		local body_mount: heiko.Piece? = if row.body_slot ~= nil then children[row.body_slot] else nil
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

local function find_row(tools: heiko.TranscriptTools?, call_id: string): heiko.ToolStepRow?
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
	tools: heiko.TranscriptTools,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: heiko.Window?
): heiko.Piece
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
