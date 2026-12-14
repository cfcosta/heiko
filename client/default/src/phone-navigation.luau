--!strict

local heiko = require("heiko")
local sidebar = require("sidebar")
local ui = heiko.ui
local DRAWER = "phone-drawer"

local function labeled(title: string, name: string, action: heiko.Action, key: string): heiko.Piece
	return ui.style(ui.button(title, action, key), {accessible_name = name})
end

local function render(window: heiko.Window, nav: heiko.Navigation, body: heiko.Piece, picker: heiko.Piece?, inspector_drawer: string?): (heiko.Piece, heiko.Overlay)
	local phone = assert(window.phone_navigation)
	local primary: {heiko.Piece} = {
		if phone.back
			then labeled(phone.title, "Back", nav.back(), "phone-back")
			else labeled(phone.project or "Projects", "Menu", nav.open_overlay(DRAWER), "phone-menu"),
		ui.button("Search", nav.phone("search"), "phone-search"),
		ui.style(ui.button("+", nav.go({route = "new_run"}), "phone-new-run"), {
			accessible_name = "New run",
			tone = "info",
		}),
	}
	local secondary: {heiko.Piece} = {}
	if phone.details then
		local details_action = if inspector_drawer ~= nil
			then nav.open_overlay(inspector_drawer)
			else nav.phone("details")
		table.insert(secondary, ui.button("Details", details_action, "phone-details"))
	end
	if phone.cancellation == "available" then
		table.insert(secondary, ui.button("Cancel", nav.phone("cancel_run"), "phone-cancel-run"))
	elseif phone.cancellation == "pending" then
		table.insert(secondary, ui.text("Cancelling…"))
	end
	if phone.unsent > 0 then
		table.insert(secondary, ui.button(tostring(phone.unsent) .. " unsent", nav.phone("outbox"), "phone-outbox"))
	end
	local header_bar = if #secondary > 0
		then ui.style(ui.stack({ui.row(primary), ui.row(secondary)}), {spacing = "small"})
		else ui.row(primary)

	local tabs: {heiko.Piece} = {}
	local labels: {heiko.Tab} = {"inbox", "issues", "runs", "more"}
	for _, tab in labels do
		local name = string.upper(string.sub(tab, 1, 1)) .. string.sub(tab, 2)
		local label = if tab == "inbox" and phone.attention > 0 then name .. " " .. tostring(phone.attention) else name
		local action = if tab == "more" then nav.open_overlay(DRAWER) else nav.tab(tab)
		local selected = if phone.drawer_open then tab == "more" else phone.tab == tab
		table.insert(tabs, ui.style(ui.button(label, action, "phone-tab-" .. tab), {
			accessible_name = name,
			selected = selected,
		}))
	end

	local tools: {heiko.Piece} = {
		ui.button("Close menu", nav.dismiss_overlay(DRAWER), "phone-menu-close"),
		ui.button("More options", nav.tab("more"), "phone-menu-options"),
	}
	if picker then
		table.insert(tools, picker)
	end
	local rows = sidebar.rows(assert(window.phone_drawer), window.virtual_lists["phone-sidebar"], nav.sidebar, "phone-sidebar", 48)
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
