--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local sidebar = require("./sidebar")
local tabs = require("./tabs")
local ui = heiko.ui
local DRAWER = "phone-drawer"

type Tab = heiko.Tab
type Phone = {
	title: string, tab: Tab, owner: string?, back: boolean, drawer_open: boolean,
	attention: number, unsent: number, details: boolean,
}

-- The bar at the top names the screen. A header that says only the same
-- name again goes away.
local function without_title(body: heiko.Piece, title: string): heiko.Piece
	if body.piece ~= "header" then return body end
	local header = body.header
	while true do
		if header.piece == "styled" then
			header = header.content
		elseif (header.piece == "row" or header.piece == "stack") and #header.children == 1 then
			header = header.children[1]
		else
			break
		end
	end
	return if header.piece == "text" and header.text == title then body.content else body
end

local function render(window: heiko.Window, nav: heiko.Navigation, body: heiko.Piece, inspector_drawer: string?): (heiko.Piece, heiko.Overlay)
	local state = window.state
	local phone: Phone = state.phone_navigation
	local owner_name = if phone.owner and #phone.owner > 0
		then phone.owner
		else "Workspaces"
	local leading = if phone.back
		then ui.style(ui.button(phone.title, kit.dispatch({ kind = "back" }), "phone-back"), {
			accessible_name = "Back",
			icon = "back",
			variant = "ghost",
		})
		else ui.style(ui.button(owner_name .. " ▾", kit.dispatch({ kind = "open_overlay", id = DRAWER }), "phone-menu"), {
			accessible_name = "Menu",
			mark = sidebar.face(owner_name, false),
			variant = "ghost",
		})
	local team = state.agent_team
	local place: { route: string }? = state.route
	local on_chat = team ~= nil and place ~= nil and place.route == "home"
	local function settings(): heiko.Piece
		return ui.style(ui.button("", { kind = "agent_workspace_settings", token = team.token }, "team-settings"),
			{ variant = "icon", icon = "settings", accessible_name = "Agent settings" })
	end
	local actions = kit.row({
		ui.style(ui.button("", kit.dispatch({ kind = "phone_nav", action = "search" }), "phone-search"), {
			accessible_name = "Search",
			icon = "search",
			variant = "ghost",
		}),
		if on_chat and not team.first_request then settings() else ui.style(
			ui.button("", kit.dispatch({ kind = "phone_nav", action = "chat" }), "phone-chat"),
			{ accessible_name = "Message your agent", icon = "pencil", variant = "ghost" }
		),
	}, "small")
	local primary_row = ui.style(ui.row({leading, actions}), {justify = "between"})
	local secondary: {heiko.Piece} = {}
	local halves = tabs.sizes(window)
	if team and halves then
		table.insert(secondary, settings())
	end
	if phone.details then
		local details_action = if inspector_drawer ~= nil
			then kit.dispatch({ kind = "open_overlay", id = inspector_drawer })
			else kit.dispatch({ kind = "phone_nav", action = "details" })
		table.insert(secondary, ui.style(ui.button("Details", details_action, "phone-details"), {variant = "ghost"}))
	end
	local run_chrome = if state ~= nil then state.run_chrome else nil
	if run_chrome ~= nil and run_chrome.kind == "ready" then
		if run_chrome.control.kind == "live" then
			table.insert(secondary, ui.style(ui.button("Stop", { kind = "run_header_cancel", run = run_chrome.run }, "phone-cancel-run"), {variant = "ghost"}))
		elseif run_chrome.control.kind == "cancelling" then
			table.insert(secondary, ui.text("Cancelling…"))
		end
	end
	if phone.unsent > 0 then
		table.insert(secondary, ui.button(tostring(phone.unsent) .. " unsent", kit.dispatch({ kind = "phone_nav", action = "outbox" }), "phone-outbox"))
	end
	local second_row = if halves
		then kit.between({ halves, kit.row(secondary, "small", "center") }, "small", "center")
		else ui.row(secondary)
	local header_bar = if halves or #secondary > 0
		then kit.stack({primary_row, second_row}, "small")
		else primary_row

	local places: {heiko.Piece} = {}
	local labels: {Tab} = {"issues", "active", "chats", "more"}
	for _, tab in labels do
		local name = string.upper(string.sub(tab, 1, 1)) .. string.sub(tab, 2)
		local action = if tab == "more"
			then kit.dispatch({ kind = "open_overlay", id = DRAWER })
			else kit.dispatch({ kind = "phone_tab", tab = tab })
		local selected = if phone.drawer_open then tab == "more" else phone.tab == tab
		local tab_style: heiko.Style = {
			accessible_name = name,
			selected = selected,
			icon = if tab == "chats" then "chat" elseif tab == "active" then "runs" else tab,
		}
		if tab == "active" and phone.attention > 0 then
			tab_style.badge = tostring(phone.attention)
		end
		table.insert(places, ui.style(ui.button(name, action, "phone-tab-" .. tab), tab_style))
	end

	local tools: {heiko.Piece} = {
		ui.button("Close menu", kit.dispatch({ kind = "dismiss_overlay", id = DRAWER }), "phone-menu-close"),
		ui.button("More options", kit.dispatch({ kind = "phone_tab", tab = "more" }), "phone-menu-options"),
	}
	local open: { tabs.Tab } = state.tabs or {}
	local drawer_data = tabs.without_tabs(state.phone_drawer, open)
	local footer: sidebar.View = { revision = drawer_data.revision, groups = { drawer_data.footer }, footer = {} }
	local groups = { sidebar.rows(drawer_data, nil, "ghost"), sidebar.rows(footer, nil, "ghost") }
	if #open > 0 then table.insert(groups, 1, tabs.rows(open)) end
	local rows = kit.stack(groups, "large")
	local menu = ui.with_header(kit.row(tools, "small"), rows)
	local drawer = ui.overlay({
		id = DRAWER,
		anchor = "phone-menu",
		alternate_anchor = "phone-tab-more",
		label = "Navigation menu",
		kind = "drawer",
		content = menu,
	})
	return ui.with_header(header_bar, ui.with_footer(if phone.back then without_title(body, phone.title) else body, ui.row(places))), drawer
end

return table.freeze({render = render})
