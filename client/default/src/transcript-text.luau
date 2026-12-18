--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function find_row(view: any?, id: string): any?
	if view == nil then
		return nil
	end
	for _, row in view.rows do
		if row.id == id then
			return row
		end
	end
	return nil
end

local function render_row(
	row: any,
	_nav: heiko.Navigation?,
	children: heiko.RootChildren
): heiko.Piece
	local kind = row.kind
	if kind.kind == "user" then
		if type(kind.mount_slot) == "string" and #kind.mount_slot > 0 then
			local mounted = children[kind.mount_slot]
			if mounted ~= nil then
				return mounted
			end
		end
		local label = if type(kind.text) == "string" and #kind.text > 0 then kind.text else "Message"
		return ui.style(
			{
				piece = "row",
				key = "transcript-user-" .. row.id,
				children = {
					ui.style(ui.badge("C"), { tone = "info" }),
					ui.style(
						ui.stack({
							ui.style(ui.text(label), { text = "body" }),
						}),
						{ surface = "card", grow = true }
					),
				},
			},
			{ spacing = "small", align = "start" }
		)
	elseif kind.kind == "assistant" then
		local rich = children[kind.rich_slot]
		if rich ~= nil then
			return rich
		end
		local parts: { heiko.Piece } = {
			ui.style(
				ui.text(if type(kind.preview) == "string" and #kind.preview > 0 then kind.preview else "Assistant"),
				{ text = "body" }
			),
		}
		for index, link in kind.links do
			if link.permitted then
				table.insert(
					parts,
					ui.button(
						link.url,
						{
							kind = "transcript_open_link",
							item = row.id,
							link_id = link.id,
							url = link.url,
						},
						"transcript-link-" .. row.id .. "-" .. tostring(index)
					)
				)
			end
		end
		return {
			piece = "stack",
			key = "transcript-assistant-" .. row.id,
			children = parts,
		}
	elseif kind.kind == "notice" then
		local tone: "bad" | "warn" | "neutral" = if kind.error
			then "bad"
			elseif kind.retry then "warn"
			else "neutral"
		local lines: { heiko.Piece } = {
			ui.style(ui.text(kind.label), { text = "body", tone = tone }),
		}
		if type(kind.detail) == "string" and #kind.detail > 0 then
			table.insert(lines, ui.style(ui.text(kind.detail), { text = "caption" }))
		end
		return {
			piece = "stack",
			key = "transcript-notice-" .. row.id,
			children = lines,
		}
	else
		local mounted = children[kind.mount_slot]
		if mounted ~= nil then
			return mounted
		end
		return {
			piece = "stack",
			key = "transcript-anchor-" .. row.id,
			children = {
				ui.style(ui.text(kind.source_label .. " · " .. kind.key), { text = "caption" }),
			},
		}
	end
end

local function render_context(
	view: any?,
	children: heiko.RootChildren
): heiko.Piece?
	if view == nil or not view.has_context or type(view.context_slot) ~= "string" or #view.context_slot == 0 then
		return nil
	end
	return children[view.context_slot]
end

local function render(
	view_arg: any,
	nav: heiko.Navigation?,
	children: heiko.RootChildren,
	window: any?
): heiko.Piece
	local view = if window and window.state and window.state.transcript_text ~= nil
		then window.state.transcript_text
		else view_arg
	local items: { heiko.Piece } = {}
	local context = render_context(view, children)
	if context ~= nil then
		table.insert(items, context)
	end
	for _, row in view.rows do
		table.insert(items, render_row(row, nav, children))
	end
	return {
		piece = "stack",
		key = "transcript-text-" .. view.run,
		children = items,
	}
end

return table.freeze({
	find_row = find_row,
	render_row = render_row,
	render_context = render_context,
	render = render,
})
