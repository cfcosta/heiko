--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function find_row(view: heiko.TranscriptTextView?, id: string): heiko.TranscriptTextRow?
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
	row: heiko.TranscriptTextRow,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local kind = row.kind
	if kind.kind == "user" then
		if kind.mount_slot ~= nil then
			local mounted = children[kind.mount_slot]
			if mounted ~= nil then
				return mounted
			end
		end
		local label = if kind.text ~= "" then kind.text else "Message"
		return {
			piece = "stack",
			key = "transcript-user-" .. row.id,
			children = {
				ui.style(ui.text(label), { text = "body" }),
			},
		}
	elseif kind.kind == "assistant" then
		local rich = children[kind.rich_slot]
		if rich ~= nil then
			return rich
		end
		local parts: { heiko.Piece } = {
			ui.style(
				ui.text(if kind.preview ~= "" then kind.preview else "Assistant"),
				{ text = "body" }
			),
		}
		for index, link in kind.links do
			if link.permitted then
				table.insert(
					parts,
					ui.button(
						link.url,
						nav.transcript_text({
							kind = "open_link",
							item = row.id,
							link_id = link.id,
							url = link.url,
						}),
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
		if kind.detail ~= nil and kind.detail ~= "" then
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
	view: heiko.TranscriptTextView?,
	children: heiko.RootChildren
): heiko.Piece?
	if view == nil or not view.has_context or view.context_slot == nil then
		return nil
	end
	return children[view.context_slot]
end

local function render(
	view: heiko.TranscriptTextView,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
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
