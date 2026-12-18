--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local registry = require("ui-registry")

local function sidebar_dispatch(compact: boolean): (heiko.SidebarAction) -> heiko.Action
	return function(act: heiko.SidebarAction): heiko.Action
		local kind = if act.kind == "toggle_group" then "sidebar_toggle_group" else "sidebar_open"
		return ({
			kind = kind,
			row = act.row,
			compact = compact,
		} :: any)
	end
end

local function row_piece(entry: heiko.SidebarRow, bind: (heiko.SidebarAction) -> heiko.Action, key_prefix: string?): heiko.Piece
	local kind = entry.kind
	if kind.kind == "heading" then
		return ui.style(ui.text(entry.label), {text = "heading"})
	end
	local style: heiko.Style = {
		selected = entry.selected,
		grow = true,
	}
	local trailing_detail: string? = if type(entry.detail) == "string" and #entry.detail > 0 then entry.detail else nil
	if kind.kind == "run" then
		style.mark = kit.run_group(kind.status)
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
	local open_key = if key_prefix then key_prefix .. "-" .. entry.id else "open"
	local open = ui.style(ui.button(entry.label, bind({kind = "open", row = entry.id}), open_key), style)
	local pieces: {heiko.Piece} = {open}
	if kind.kind == "run" then
		if kind.child then
			table.insert(pieces, 1, ui.style(ui.text("    "), {text = "caption"}))
		end
		if kind.collapsed ~= nil then
			local verb = if kind.collapsed then "Expand" else "Collapse"
			local glyph = if kind.collapsed then "▸" else "▾"
			local toggle_key = if key_prefix then key_prefix .. "-toggle-" .. entry.id else "toggle"
			table.insert(pieces, ui.style(ui.button(glyph, bind({kind = "toggle_group", row = entry.id}), toggle_key), {
				accessible_name = verb .. " runs under " .. entry.label,
				variant = "ghost",
			}))
		end
	elseif trailing_detail then
		table.insert(pieces, ui.style(ui.text(trailing_detail), {text = "caption"}))
	end
	return ui.style(ui.row(pieces), {spacing = "small", align = "center"})
end

local function footer_piece(sidebar: heiko.Sidebar, bind: (heiko.SidebarAction) -> heiko.Action): heiko.Piece?
	local footer_rows = sidebar.footer_rows
	if not footer_rows or #footer_rows == 0 then
		return nil
	end
	local items: {heiko.Piece} = {}
	for _, entry in footer_rows do
		table.insert(items, row_piece(entry, bind, "footer"))
	end
	return ui.style(ui.stack(items), {spacing = "none"})
end

local function virtual_rows(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, bind: (heiko.SidebarAction) -> heiko.Action, key: string, row_height: number?): heiko.Piece
	local source: heiko.VirtualSource = {
		key = key,
		count = sidebar.count,
		revision = sidebar.revision,
		row_height = row_height or 28,
		locate = function(anchor: string): number?
			for i, entry in sidebar.rows do
				if entry.id == anchor then
					return sidebar.start + i - 1
				end
			end
			return sidebar.anchor_index
		end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local entry = sidebar.rows[index - sidebar.start + 1]
				if entry ~= nil then
					table.insert(rows, {id = entry.id, content = row_piece(entry, bind)})
				end
			end
			return {revision = sidebar.revision, rows = rows}
		end,
	}
	return ui.virtual_list(source, viewport)
end

local function rows(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, bind: (heiko.SidebarAction) -> heiko.Action, key: string, row_height: number?): heiko.Piece
	local list = virtual_rows(sidebar, viewport, bind, key, row_height)
	local footer = footer_piece(sidebar, bind)
	if footer then
		return ui.with_footer(list, footer)
	end
	return list
end

local function nav_item_route(item: registry.NavItemEntry): (string, string)
	local pkg, page = string.match(item.route, "^([^/]+)/(.+)$")
	if pkg ~= nil and page ~= nil then
		return pkg, page
	end
	return item.plugin or "default", item.route
end

local function nav_item_selected(item: registry.NavItemEntry, window: heiko.Window, pkg: string, page: string): boolean
	local nav_route: any = if window.navigation ~= nil then window.navigation.route else nil
	if type(nav_route) == "table" and nav_route.route == "plugin" and type(nav_route.address) == "table" then
		local addr = nav_route.address
		if addr.package == pkg and addr.page == page then
			return true
		end
		if addr.page == item.route or (type(addr.package) == "string" and type(addr.page) == "string" and (addr.package .. "/" .. addr.page) == item.route) then
			return true
		end
	end
	local state: any = (window :: any).state
	if type(state) == "table" and type(state.route) == "string" and state.route == item.route then
		return true
	end
	return false
end

local function nav_item_piece(item: registry.NavItemEntry, window: heiko.Window, navigation: heiko.Navigation): heiko.Piece
	local pkg, page = nav_item_route(item)
	local style: heiko.Style = {
		selected = nav_item_selected(item, window, pkg, page),
		grow = true,
	}
	if item.icon ~= nil then
		style.icon = item.icon
	end
	local action = navigation.go({
		route = "plugin",
		address = { package = pkg, page = page, params = {} },
	})
	return ui.style(ui.row({ ui.style(ui.button(item.label, action, "nav-" .. item.id), style) }), { spacing = "small", align = "center" })
end

local function render(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, navigation: heiko.Navigation, children: heiko.RootChildren, picker: heiko.Piece?, window: heiko.Window?): heiko.Piece
	local bind = sidebar_dispatch(false)
	local pieces: {heiko.Piece} = {}
	local brand = children["native/sidebar-brand"]
	if brand then
		table.insert(pieces, brand)
	end
	local project_picker = picker or children["native/project-picker"]
	if project_picker then
		table.insert(pieces, project_picker)
	end
	table.insert(pieces, virtual_rows(sidebar, viewport, bind, "desktop-sidebar"))
	if window ~= nil then
		for _, item in registry.nav_items(window) do
			table.insert(pieces, nav_item_piece(item, window, navigation))
		end
		local slot_ctx = { sidebar = sidebar, navigation = navigation, children = children }
		for _, entry in registry.slot("sidebar.entries", window, slot_ctx) do
			table.insert(pieces, entry)
		end
	end
	local footer = footer_piece(sidebar, bind)
	if footer then
		table.insert(pieces, footer)
	end
	return ui.style(ui.stack(pieces), {spacing = "none"})
end

return table.freeze({render = render, rows = rows, dispatch = sidebar_dispatch})
