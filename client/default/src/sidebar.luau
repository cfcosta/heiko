--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function row_piece(entry: heiko.SidebarRow, bind: (heiko.SidebarAction) -> heiko.Action): heiko.Piece
	local kind = entry.kind
	if kind.kind == "heading" then
		return ui.style(ui.text(entry.label), {text = "heading"})
	end
	local style: heiko.Style = {
		selected = entry.selected,
	}
	local trailing_detail = entry.detail
	if kind.kind == "run" then
		style.mark = kind.status
		trailing_detail = nil
	elseif entry.label == "New run" then
		style.icon = "plus"
		if trailing_detail then
			local keys = string.gsub(trailing_detail, "%+", " ")
			style.kbd = string.lower(keys)
			trailing_detail = nil
		end
	elseif entry.label == "Search" then
		style.icon = "search"
		if trailing_detail then
			local keys = string.gsub(trailing_detail, "%+", " ")
			style.kbd = string.lower(keys)
			trailing_detail = nil
		end
	elseif entry.label == "Inbox" and trailing_detail then
		style.badge = trailing_detail
		trailing_detail = nil
	end
	local open = ui.style(ui.button(entry.label, bind({kind = "open", row = entry.id}), "open"), style)
	local pieces: {heiko.Piece} = {open}
	if kind.kind == "run" then
		if kind.child then
			table.insert(pieces, 1, ui.style(ui.text("  "), {text = "caption"}))
		end
		if kind.collapsed ~= nil then
			local verb = if kind.collapsed then "Expand" else "Collapse"
			local glyph = if kind.collapsed then "▸" else "▾"
			table.insert(pieces, ui.style(ui.button(glyph, bind({kind = "toggle_group", row = entry.id}), "toggle"), {
				accessible_name = verb .. " runs under " .. entry.label,
				variant = "ghost",
			}))
		end
	elseif trailing_detail then
		table.insert(pieces, ui.style(ui.text(trailing_detail), {text = "caption"}))
	end
	return ui.style(ui.row(pieces), {spacing = "small"})
end

local function rows(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, bind: (heiko.SidebarAction) -> heiko.Action, key: string, row_height: number?): heiko.Piece
	local source: heiko.VirtualSource = {
		key = key,
		count = sidebar.count,
		revision = sidebar.revision,
		row_height = row_height or 36,
		locate = function(_)
			return sidebar.anchor_index
		end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = sidebar.rows[index - sidebar.start + 1]
				table.insert(rows, {id = entry.id, content = row_piece(entry, bind)})
			end
			return {revision = sidebar.revision, rows = rows}
		end,
	}
	return ui.virtual_list(source, viewport)
end

local function render(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, navigation: heiko.Navigation, children: heiko.RootChildren, picker: heiko.Piece?, mcp_entry: heiko.Piece?): heiko.Piece
	local pieces: {heiko.Piece} = {}
	local brand = children["native/sidebar-brand"]
	if brand then
		table.insert(pieces, brand)
	end
	local project_picker = picker or children["native/project-picker"]
	if project_picker then
		table.insert(pieces, project_picker)
	end
	table.insert(pieces, rows(sidebar, viewport, navigation.sidebar, "desktop-sidebar"))
	if mcp_entry then
		table.insert(pieces, mcp_entry)
	end
	return ui.style(ui.stack(pieces), {spacing = "none"})
end

return table.freeze({render = render, rows = rows})
