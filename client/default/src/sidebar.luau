--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local registry = require("./ui-registry")

local function initials(name: string): string
	if type(name) ~= "string" or #name == 0 then
		return "P"
	end
	local first = utf8.offset(name, 2)
	local letter = if first then string.sub(name, 1, first - 1) else name
	return string.upper(letter)
end

local function avatar(name:string,selected:boolean):string
    return (if selected then "owner-filled:" else "owner:") .. initials(name)
end

local function row_piece(entry: heiko.SidebarRow, key_prefix: string?): heiko.Piece
	local kind = entry.kind
	if kind.kind == "heading" then
		return kit.heading(entry.label)
	end
	local style: heiko.Style = {
		selected = entry.selected,
		grow = true,
	}
	local trailing_detail: string? = if type(entry.detail) == "string" and #entry.detail > 0 then entry.detail else nil
	if kind.kind == "owner" then
        style.mark=avatar(entry.label,entry.selected)
    elseif kind.kind == "run" then
		style.mark = kind.status
		trailing_detail = nil
	else
        style.icon = kind.icon
        if trailing_detail and (entry.id == "nav-new-run" or entry.id == "btn-search") then
            local keys = string.gsub(trailing_detail, "%+", " ")
            style.kbd = string.lower(keys)
            trailing_detail = nil
        elseif trailing_detail and entry.id == "nav-inbox" then
            style.badge = trailing_detail
            trailing_detail = nil
        end
    end
	local open_key = if key_prefix then key_prefix .. "-" .. entry.id else "open"
	local open = ui.style(ui.button(entry.label, {kind = "sidebar_open", row = entry.id}, open_key), style)
	local pieces: {heiko.Piece} = {open}
	if trailing_detail then
		table.insert(pieces, kit.caption(trailing_detail))
	end
	return ui.style(ui.row(pieces), {spacing = "small", align = "center"})
end

local function footer_piece(sidebar: heiko.Sidebar): heiko.Piece?
	local footer_rows = sidebar.footer_rows
	if not footer_rows or #footer_rows == 0 then
		return nil
	end
	local items: {heiko.Piece} = {}
	for _, entry in footer_rows do
		table.insert(items, row_piece(entry, "footer"))
	end
	return kit.stack(items, "none")
end

local function virtual_rows(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, key: string, row_height: number?): heiko.Piece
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
					table.insert(rows, {id = entry.id, content = row_piece(entry)})
				end
			end
			return {revision = sidebar.revision, rows = rows}
		end,
	}
	return ui.virtual_list(source, viewport)
end

local function rows(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, key: string, row_height: number?): heiko.Piece
	local list = virtual_rows(sidebar, viewport, key, row_height)
	local footer = footer_piece(sidebar)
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
	local state: any = (window :: any).state
	local nav_route: any = if state ~= nil then state.route else nil
	if type(nav_route) == "table" and nav_route.route == "plugin" and type(nav_route.address) == "table" then
		local addr = nav_route.address
		if addr.package == pkg and addr.page == page then
			return true
		end
		if addr.page == item.route or (type(addr.package) == "string" and type(addr.page) == "string" and (addr.package .. "/" .. addr.page) == item.route) then
			return true
		end
	end
	if type(state) == "table" and type(state.route) == "string" and state.route == item.route then
		return true
	end
	return false
end

local function nav_item_piece(item: registry.NavItemEntry, window: heiko.Window, _navigation: heiko.Navigation): heiko.Piece
	local pkg, page = nav_item_route(item)
	local style: heiko.Style = {
		selected = nav_item_selected(item, window, pkg, page),
		grow = true,
	}
	if item.icon ~= nil then
		style.icon = item.icon
	end
	local action: any = {
		kind = "navigate_route",
		route = {
			route = "plugin",
			address = { package = pkg, page = page, params = {} },
		},
	}
	return ui.style(ui.row({ ui.style(ui.button(item.label, action, "nav-" .. item.id), style) }), { spacing = "small", align = "center" })
end

local function render(sidebar: heiko.Sidebar, viewport: heiko.VirtualViewport?, navigation: heiko.Navigation, children: heiko.RootChildren, window: heiko.Window?): heiko.Piece
	local pieces: {heiko.Piece} = {}
	local brand = children["native/sidebar-brand"]
	if brand then
		table.insert(pieces, brand)
	end
	table.insert(pieces, virtual_rows(sidebar, viewport, "desktop-sidebar"))
	if window ~= nil then
		for _, item in registry.nav_items(window) do
			table.insert(pieces, nav_item_piece(item, window, navigation))
		end
		local slot_ctx = { sidebar = sidebar, navigation = navigation, children = children }
		for _, entry in registry.slot("sidebar.entries", window, slot_ctx) do
			table.insert(pieces, entry)
		end
	end
	local footer = footer_piece(sidebar)
	if footer then
		table.insert(pieces, footer)
	end
	return kit.stack(pieces, "none")
end

return table.freeze({render = render, rows = rows, avatar=avatar})
