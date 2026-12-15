--!strict

local heiko = require("heiko")
local sidebar = require("sidebar")
local ui = heiko.ui
local DRAWER = "phone-drawer"

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function initials(name: string): string
	if type(name) ~= "string" or #name == 0 then
		return "P"
	end
	local first = utf8.offset(name, 2)
	local letter = if first then string.sub(name, 1, first - 1) else name
	return string.upper(letter)
end

local function render(window: heiko.Window, nav: heiko.Navigation, body: heiko.Piece, picker: heiko.Piece?, inspector_drawer: string?): (heiko.Piece, heiko.Overlay)
	local state = (window :: any).state
	local phone = assert((state and state.phone_navigation) or window.phone_navigation)
	local project_name = if type(phone.project) == "string" and #phone.project > 0
		then phone.project
		else "Projects"
	local leading = if phone.back
		then ui.style(ui.button(phone.title, dispatch({ kind = "back" }), "phone-back"), {
			accessible_name = "Back",
			icon = "back",
			variant = "ghost",
		})
		else ui.style(ui.button(project_name, nav.open_overlay(DRAWER), "phone-menu"), {
			accessible_name = "Menu",
			mark = "project-filled:" .. initials(project_name),
			variant = "ghost",
		})
	local actions = ui.style(ui.row({
		ui.style(ui.button("", dispatch({ kind = "phone_nav", action = "search" }), "phone-search"), {
			accessible_name = "Search",
			icon = "search",
			variant = "ghost",
		}),
		ui.style(ui.button("", dispatch({ kind = "navigate", route = "new_run" }), "phone-new-run"), {
			accessible_name = "New run",
			icon = "plus",
			variant = "ghost",
		}),
	}), {spacing = "small"})
	local primary_row = ui.style(ui.row({leading, actions}), {justify = "between"})
	local secondary: {heiko.Piece} = {}
	if phone.details then
		local details_action = if inspector_drawer ~= nil
			then nav.open_overlay(inspector_drawer)
			else dispatch({ kind = "phone_nav", action = "details" })
		table.insert(secondary, ui.style(ui.button("Details", details_action, "phone-details"), {variant = "ghost"}))
	end
	if phone.cancellation == "available" then
		table.insert(secondary, ui.style(ui.button("Cancel", dispatch({ kind = "phone_nav", action = "cancel_run" }), "phone-cancel-run"), {variant = "danger"}))
	elseif phone.cancellation == "pending" then
		table.insert(secondary, ui.text("Cancelling…"))
	end
	if phone.unsent > 0 then
		table.insert(secondary, ui.button(tostring(phone.unsent) .. " unsent", dispatch({ kind = "phone_nav", action = "outbox" }), "phone-outbox"))
	end
	local header_bar = if #secondary > 0
		then ui.style(ui.stack({primary_row, ui.row(secondary)}), {spacing = "small"})
		else primary_row

	local tabs: {heiko.Piece} = {}
	local labels: {heiko.Tab} = {"inbox", "issues", "runs", "more"}
	for _, tab in labels do
		local name = string.upper(string.sub(tab, 1, 1)) .. string.sub(tab, 2)
		local action = if tab == "more"
			then nav.open_overlay(DRAWER)
			else dispatch({ kind = "phone_tab", tab = tab })
		local selected = if phone.drawer_open then tab == "more" else phone.tab == tab
		local tab_style: heiko.Style = {
			accessible_name = name,
			selected = selected,
			icon = tab,
		}
		if tab == "inbox" and phone.attention > 0 then
			tab_style.badge = tostring(phone.attention)
		end
		table.insert(tabs, ui.style(ui.button(name, action, "phone-tab-" .. tab), tab_style))
	end

	local tools: {heiko.Piece} = {
		ui.button("Close menu", nav.dismiss_overlay(DRAWER), "phone-menu-close"),
		ui.button("More options", dispatch({ kind = "phone_tab", tab = "more" }), "phone-menu-options"),
	}
	if picker then
		table.insert(tools, picker)
	end
	local drawer_data: heiko.Sidebar = assert((state and state.phone_drawer) or window.phone_drawer)
	local rows = sidebar.rows(drawer_data, window.virtual_lists["phone-sidebar"], sidebar.dispatch(true), "phone-sidebar", 48)
	local menu = ui.with_header(ui.style(ui.row(tools), {spacing = "small"}), rows)
	local drawer = ui.overlay({
		id = DRAWER,
		anchor = "phone-menu",
		alternate_anchor = "phone-tab-more",
		label = "Navigation menu",
		kind = "drawer",
		content = menu,
	})
	return ui.with_header(header_bar, ui.with_footer(body, ui.row(tabs))), drawer
end

return table.freeze({render = render})
