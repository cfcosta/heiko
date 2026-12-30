--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

export type ToolCard = {
	call_id: string,
	subject: string,
	hints: { { label: string, tone: "neutral" | "good" | "bad" } },
	failed: string?,
	truncated: boolean,
} & ({ body_kind: "args", pairs: { { key: string, value: string } } }
	| { body_kind: "error" | "text" | "partial" | "structured", preview: string })

export type View = {
	sidebar: { label: string },
	status: { owner: string, state: string, tone: "quiet" | "warn" | "danger" }?,
	cards: { ToolCard },
}

local function render_sidebar(
	view: View,
	_nav: heiko.Navigation,
	selected: boolean?
): heiko.Piece?
	local entry = view.sidebar
	if entry == nil then
		return nil
	end
	local open = ui.style(
		ui.button(
			entry.label,
			{
				kind = "mcp_contributions_open_servers",
			},
			"mcp-sidebar-servers"
		),
		{
			icon = "plug",
			selected = selected == true,
			grow = true,
		}
	)
	return ui.style(ui.row({ open }), { spacing = "small", align = "center" })
end

local function render_status(
	view: View,
	_nav: heiko.Navigation
): heiko.Piece?
	local status = view.status
	if status == nil then
		return nil
	end
	local owner = if status.owner == "heiko-mcp" then "MCP" else status.owner
	local label = owner .. " · " .. status.state
	local btn = ui.style(
		ui.button(
			label,
			{
				kind = "mcp_contributions_open_servers",
			},
			"mcp-status-open-servers"
		),
		{
			icon = "plug",
			variant = "ghost",
			tone = kit.status_tone(status.tone),
		}
	)
	return ui.style(ui.row({ btn }), { spacing = "small", align = "center" })
end

local function render_card(
	card: ToolCard,
	_view: View,
	_nav: heiko.Navigation
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		kit.body(card.subject),
	}
	for _, stamp in ipairs(card.hints) do
		table.insert(
			header_parts,
			ui.style(ui.badge(stamp.label, false), { tone = stamp.tone })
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
	view: View,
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
	view: View,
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
	render_card = render_card,
	render_cards = render_cards,
})
