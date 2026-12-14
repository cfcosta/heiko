--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function status_tone(tone: heiko.McpStatusTone): "neutral" | "warn" | "bad"
	if tone == "warn" then
		return "warn"
	elseif tone == "danger" then
		return "bad"
	end
	return "neutral"
end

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
	nav: heiko.Navigation
): heiko.Piece?
	local entry = view.sidebar
	if entry == nil then
		return nil
	end
	return ui.button(
		entry.label,
		nav.mcp_contributions({
			kind = "open_servers",
			project = entry.project,
		}),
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
			ui.style(ui.text(status.owner), { text = "caption" }),
			ui.style(ui.text(status.state), {
				text = "caption",
				tone = status_tone(status.tone),
			}),
		}),
		{ spacing = "small", align = "center" }
	)
end

local function render_pending(
	item: heiko.McpPendingApproval,
	nav: heiko.Navigation
): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				ui.style(ui.text("MCP servers"), { text = "caption" }),
				ui.style(ui.text(item.server .. " asks to start"), { text = "body" }),
			}),
			{ spacing = "small", align = "center" }
		),
		ui.style(ui.text(item.prompt), { text = "caption" }),
	}

	if item.repo ~= "" or item.transport ~= "" then
		local meta = if item.repo ~= "" and item.transport ~= ""
			then item.repo .. " · " .. item.transport
			elseif item.repo ~= "" then item.repo
			else item.transport
		table.insert(items, ui.style(ui.text(meta), { text = "caption" }))
	end

	if item.entry_preview ~= "" then
		table.insert(items, ui.style(ui.text(item.entry_preview), { text = "caption" }))
	end

	table.insert(
		items,
		ui.style(
			ui.row({
				ui.style(
					ui.button(
						"Approve",
						nav.mcp_contributions({
							kind = "approve_pending",
							project = item.project,
							server = item.server,
							hash = item.hash,
						}),
						"mcp-approve:" .. item.server .. ":" .. item.hash
					),
					{ tone = "info" }
				),
				ui.button(
					"Not now",
					nav.mcp_contributions({
						kind = "defer_pending",
						project = item.project,
						server = item.server,
						hash = item.hash,
					}),
					"mcp-defer:" .. item.server .. ":" .. item.hash
				),
				ui.button(
					"All servers",
					nav.mcp_contributions({
						kind = "open_servers",
						project = item.project,
					}),
					"mcp-all-servers:" .. item.server .. ":" .. item.hash
				),
			}),
			{ spacing = "small", align = "center" }
		)
	)

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_inbox(
	view: heiko.McpContributions,
	nav: heiko.Navigation
): heiko.Piece?
	if #view.inbox == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, pending in ipairs(view.inbox) do
		table.insert(items, render_pending(pending, nav))
	end
	return ui.style(ui.stack(items), { spacing = "normal" })
end

local function render_card(
	card: heiko.McpToolCard,
	_view: heiko.McpContributions,
	_nav: heiko.Navigation
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		ui.style(ui.text(card.subject), { text = "body" }),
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

	if card.failed ~= nil and card.failed ~= "" then
		table.insert(sections, ui.style(ui.text(card.failed), { text = "caption", tone = "bad" }))
	end

	if card.body_kind == "args" then
		for _, pair in ipairs(card.pairs) do
			table.insert(
				sections,
				ui.style(ui.text(pair.key .. ": " .. pair.value), { text = "caption" })
			)
		end
	elseif card.preview ~= "" then
		local preview_tone: "neutral" | "bad" = if card.body_kind == "error" then "bad" else "neutral"
		table.insert(
			sections,
			ui.style(ui.text(card.preview), { text = "caption", tone = preview_tone })
		)
	end

	if card.truncated then
		table.insert(sections, ui.style(ui.text("Output truncated"), { text = "caption" }))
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
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function find_card(
	view: heiko.McpContributions?,
	call_id: string
): heiko.McpToolCard?
	if view == nil then
		return nil
	end
	for _, card in ipairs(view.cards) do
		if card.call_id == call_id then
			return card
		end
	end
	return nil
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
	return ui.style(ui.stack(sections), { spacing = "normal" })
end

return table.freeze({
	render = render,
	render_sidebar = render_sidebar,
	render_status = render_status,
	render_inbox = render_inbox,
	render_card = render_card,
	render_cards = render_cards,
	find_card = find_card,
})
