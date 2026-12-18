--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

local function hint_tone(tone: heiko.McpHintTone): "neutral" | "good" | "bad"
	if tone == "good" then
		return "good"
	elseif tone == "bad" then
		return "bad"
	end
	return "neutral"
end

local function render_sidebar(
	view: heiko.McpContributions,
	_nav: heiko.Navigation
): heiko.Piece?
	local entry = view.sidebar
	if entry == nil then
		return nil
	end
	return ui.button(
		entry.label,
		{
			kind = "mcp_contributions_open_servers",
			project = entry.project,
		},
		"mcp-sidebar-servers"
	)
end

local function render_status(
	view: heiko.McpContributions,
	_nav: heiko.Navigation
): heiko.Piece?
	local status = view.status
	if status == nil then
		return nil
	end
	return ui.style(
		ui.row({
			kit.caption(status.owner),
			ui.style(ui.text(status.state), {
				text = "caption",
				tone = kit.status_tone(status.tone),
			}),
		}),
		{ spacing = "small", align = "center" }
	)
end

local function render_pending(
	item: heiko.McpPendingApproval
): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				kit.caption("MCP servers"),
				kit.body(item.server .. " asks to start"),
			}),
			{ spacing = "small", align = "center" }
		),
		kit.caption(item.prompt),
	}

	if item.repo ~= "" or item.transport ~= "" then
		local meta = if item.repo ~= "" and item.transport ~= ""
			then item.repo .. " · " .. item.transport
			elseif item.repo ~= "" then item.repo
			else item.transport
		table.insert(items, kit.caption(meta))
	end

	table.insert(
		items,
		ui.style(
			ui.row({
				ui.style(
					ui.button(
						"Approve",
						{
							kind = "mcp_contributions_approve_pending",
							project = item.project,
							server = item.server,
							hash = item.hash,
						},
						"mcp-approve:" .. item.server .. ":" .. item.hash
					),
					{ tone = "info" }
				),
				ui.button(
					"Not now",
					{
						kind = "mcp_contributions_defer_pending",
						project = item.project,
						server = item.server,
						hash = item.hash,
					},
					"mcp-defer:" .. item.server .. ":" .. item.hash
				),
				ui.button(
					"All servers",
					{
						kind = "mcp_contributions_open_servers",
						project = item.project,
					},
					"mcp-all-servers:" .. item.server .. ":" .. item.hash
				),
			}),
			{ spacing = "small", align = "center" }
		)
	)

	return kit.stack(items, "small")
end

local function render_inbox(
	view: heiko.McpContributions,
	_nav: heiko.Navigation
): heiko.Piece?
	if #view.inbox == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, pending in ipairs(view.inbox) do
		table.insert(items, render_pending(pending))
	end
	return kit.stack(items, "normal")
end

local function render_card(
	card: heiko.McpToolCard,
	_view: heiko.McpContributions,
	_nav: heiko.Navigation
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		kit.body(card.subject),
	}
	for _, stamp in ipairs(card.hints) do
		table.insert(
			header_parts,
			ui.style(ui.badge(stamp.label, false), { tone = hint_tone(stamp.tone) })
		)
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small", align = "center" }),
	}

	if type(card.failed) == "string" and #card.failed > 0 then
		table.insert(sections, kit.caption(card.failed, "bad"))
	end

	if card.body_kind == "args" then
		for _, pair in ipairs(card.pairs) do
			table.insert(
				sections,
				kit.caption(pair.key .. ": " .. pair.value)
			)
		end
	elseif card.preview ~= "" then
		local preview_tone: "neutral" | "bad" = if card.body_kind == "error" then "bad" else "neutral"
		table.insert(
			sections,
			kit.caption(card.preview, preview_tone)
		)
	end

	if card.truncated then
		table.insert(sections, kit.caption("Output truncated"))
	end

	return {
		piece = "stack",
		key = "mcp-card:" .. card.call_id,
		children = sections,
	}
end

local function render_cards(
	view: heiko.McpContributions,
	nav: heiko.Navigation
): heiko.Piece?
	if #view.cards == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, card in ipairs(view.cards) do
		table.insert(items, render_card(card, view, nav))
	end
	return kit.stack(items, "small")
end

local function render(
	view: heiko.McpContributions,
	nav: heiko.Navigation
): heiko.Piece?
	local sections: { heiko.Piece } = {}
	local sidebar = render_sidebar(view, nav)
	if sidebar ~= nil then
		table.insert(sections, sidebar)
	end
	local status = render_status(view, nav)
	if status ~= nil then
		table.insert(sections, status)
	end
	local inbox = render_inbox(view, nav)
	if inbox ~= nil then
		table.insert(sections, inbox)
	end
	local cards = render_cards(view, nav)
	if cards ~= nil then
		table.insert(sections, cards)
	end
	if #sections == 0 then
		return nil
	end
	return kit.stack(sections, "normal")
end

return table.freeze({
	render = render,
	render_sidebar = render_sidebar,
	render_status = render_status,
	render_inbox = render_inbox,
	render_card = render_card,
	render_cards = render_cards,
})
