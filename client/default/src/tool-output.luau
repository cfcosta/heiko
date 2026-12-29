--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type ToolOutputSearchMatch = {
	path: string, number: number, text: string, matched: boolean, spans: { { number } },
}
type ToolOutputCard = {
	call_id: string, tool: string, subject: string, mark: string, mark_slot: string?, receipt_slot: string?,
	family: "command" | "read" | "listing" | "find" | "grep" | "artifact_read" | "unavailable",
	receipt: { { text: string, tone: "neutral" | "good" | "warn" | "bad" | "info" } },
	lines: { { number: number?, text: string, bad: boolean } }, matches: { ToolOutputSearchMatch },
	names: { string }, foot: { string }, failed: string?, unavailable_reason: string?,
	total_lines: number, page: number, expanded: boolean,
}
export type View = { cards: { ToolOutputCard }, supported_tools: { string }, page_size: number }

local function supports_tool(view: View?, tool: string): boolean
	if view == nil or type(view.supported_tools) ~= "table" then
		return false
	end
	for _, name in view.supported_tools do
		if name == tool then
			return true
		end
	end
	return false
end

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

local function has_body(card: ToolOutputCard): boolean
	return #card.lines > 0
		or #card.matches > 0
		or #card.names > 0
		or #card.foot > 0
		or card.total_lines > 0
		or card.family == "unavailable"
		or card.unavailable_reason ~= nil
end

local function page_count(card: ToolOutputCard, page_size: number?): number
	if card.total_lines <= 0 then
		return 1
	end
	local size = if type(page_size) == "number" and page_size > 0 then page_size else 64
	return math.ceil(card.total_lines / size)
end

local function render_receipt_fallback(card: ToolOutputCard): heiko.Piece?
	if #card.receipt == 0 then
		return nil
	end
	local parts: { string } = {}
	local has_bad = false
	local has_warn = false
	local has_good = false
	for _, part in card.receipt do
		table.insert(parts, part.text)
		if part.tone == "bad" then
			has_bad = true
		elseif part.tone == "warn" then
			has_warn = true
		elseif part.tone == "good" then
			has_good = true
		end
	end
	local tone: "neutral" | "good" | "warn" | "bad" | "info" = if has_bad
		then "bad"
		elseif has_warn then "warn"
		elseif has_good then "good"
		else "neutral"
	return kit.caption(table.concat(parts, " · "), tone)
end

local function render_match_line(item: ToolOutputSearchMatch): heiko.Piece
	local sep = if item.matched then ":" else "-"
	local prefix = item.path .. sep .. tostring(item.number) .. sep .. " "
	local row_parts: { heiko.Piece } = {
		kit.caption(prefix, "neutral"),
	}

	if item.matched and #item.spans > 0 then
		local text = item.text
		local len = #text
		local cursor = 1
		for _, span in item.spans do
			local start_idx = span[1]
			local end_idx = span[2]
			if
				start_idx ~= nil
				and end_idx ~= nil
				and start_idx >= cursor
				and start_idx <= end_idx
				and end_idx <= len
			then
				if start_idx > cursor then
					table.insert(
						row_parts,
						kit.caption(string.sub(text, cursor, start_idx - 1))
					)
				end
				table.insert(
					row_parts,
					kit.caption(string.sub(text, start_idx, end_idx), "warn")
				)
				cursor = end_idx + 1
			end
		end
		if cursor <= len then
			table.insert(row_parts, kit.caption(string.sub(text, cursor, len)))
		end
	else
		table.insert(row_parts, kit.caption(item.text))
	end

	return ui.style(ui.row(row_parts), { spacing = "none", align = "center" })
end

local function render_body(card: ToolOutputCard, page_size: number?): heiko.Piece
	local sections: { heiko.Piece } = {}

	local pages = page_count(card, page_size)
	if pages > 1 then
		local pager_parts: { heiko.Piece } = {
			ui.style(
				ui.text("Page " .. tostring(card.page + 1) .. " of " .. tostring(pages)),
				{ text = "caption", tone = "neutral" }
			),
		}
		if card.page > 0 then
			table.insert(
				pager_parts,
				ui.button(
					"Previous",
					{
						kind = "tool_output_set_page",
						call_id = card.call_id,
						page = card.page - 1,
					},
					"tool-output-prev-" .. card.call_id
				)
			)
		end
		if card.page + 1 < pages then
			table.insert(
				pager_parts,
				ui.button(
					"Next",
					{
						kind = "tool_output_set_page",
						call_id = card.call_id,
						page = card.page + 1,
					},
					"tool-output-next-" .. card.call_id
				)
			)
		end
		table.insert(sections, ui.style(ui.row(pager_parts), { spacing = "small", align = "center" }))
	end

	if card.family == "unavailable" then
		local reason = card.unavailable_reason or "Tool output unavailable"
		table.insert(sections, kit.caption(reason, "bad"))
	elseif card.family == "grep" then
		if #card.matches == 0 then
			table.insert(sections, kit.caption("No matches"))
		else
			for _, item in card.matches do
				table.insert(sections, render_match_line(item))
			end
		end
	elseif card.family == "listing" or card.family == "find" then
		if #card.names == 0 then
			table.insert(sections, kit.caption("Empty"))
		else
			for _, name in card.names do
				table.insert(sections, kit.caption(name))
			end
		end
	else
		if #card.lines == 0 then
			if card.failed ~= nil and card.failed ~= "" then
				table.insert(sections, kit.caption(card.failed, "bad"))
			elseif #card.foot == 0 then
				table.insert(sections, kit.caption("No output"))
			end
		else
			for _, line in card.lines do
				local label = if line.number ~= nil then tostring(line.number) .. " " .. line.text else line.text
				local tone: "neutral" | "bad" = if line.bad then "bad" else "neutral"
				table.insert(sections, kit.caption(label, tone))
			end
		end
	end

	if #card.foot > 0 then
		local foot_parts: { string } = {}
		for _, part in card.foot do
			table.insert(foot_parts, part)
		end
		table.insert(
			sections,
			kit.caption(table.concat(foot_parts, " · "), "neutral")
		)
	end

	return kit.stack(sections, "none")
end

local function render_card(
	card: ToolOutputCard,
	nav: heiko.Navigation,
	children: heiko.RootChildren?,
	page_size: number?
): heiko.Piece
	local left_parts: { heiko.Piece } = {}

	local mark_mount: heiko.Piece? = if children ~= nil and card.mark_slot ~= nil
		then children[card.mark_slot]
		else nil
	if mark_mount ~= nil then
		table.insert(left_parts, mark_mount)
	elseif card.mark ~= "none" and card.mark ~= "" then
		table.insert(left_parts, ui.style(ui.badge(card.mark), { tone = tone_for_mark(card.mark) }))
	end

	-- Tool verb and subject are strictly inert display text (never executable buttons).
	table.insert(left_parts, kit.mono(card.tool, "info"))
	if card.subject ~= "" then
		-- The subject takes what is left of the line and wraps: a long
		-- command does not run under the controls or past the edge.
		table.insert(left_parts, ui.style(ui.text(card.subject), { text = "mono", grow = true }))
	end

	local right_parts: { heiko.Piece } = {}
	local receipt_mount: heiko.Piece? = if children ~= nil and card.receipt_slot ~= nil
		then children[card.receipt_slot]
		else nil
	if receipt_mount ~= nil then
		table.insert(right_parts, receipt_mount)
	else
		local fallback_receipt = render_receipt_fallback(card)
		if fallback_receipt ~= nil then
			table.insert(right_parts, fallback_receipt)
		end
	end

	if has_body(card) then
		local toggle_label = if card.expanded then "Hide" else "Show"
		table.insert(
			right_parts,
			ui.style(
				ui.button(
					toggle_label,
					{ kind = "tool_output_toggle_expand", call_id = card.call_id },
					"tool-output-toggle-" .. card.call_id
				),
				{ selected = card.expanded, accessible_name = toggle_label .. " " .. card.tool, variant = "ghost" }
			)
		)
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

	if card.expanded and has_body(card) then
		table.insert(sections, render_body(card, page_size))
	end

	return kit.stack(sections, "none")
end

local function render(
	view: View,
	nav: heiko.Navigation,
	children: heiko.RootChildren?
): heiko.Piece
	local items: { heiko.Piece } = {}
	for _, card in view.cards do
		table.insert(items, render_card(card, nav, children, view.page_size))
	end
	return kit.stack(items, "small")
end

return table.freeze({
	render = render,
	render_card = render_card,
	supports_tool = supports_tool,
	tone_for_mark = tone_for_mark,
})
