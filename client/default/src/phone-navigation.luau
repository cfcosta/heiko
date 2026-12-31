--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local sidebar = require("./sidebar")
local ui = heiko.ui
local DRAWER = "phone-drawer"

type Tab = heiko.Tab
type Phone = {
	title: string, tab: Tab, owner: string?, back: boolean, drawer_open: boolean,
	attention: number, unsent: number, details: boolean,
}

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
	local actions = kit.row({
		ui.style(ui.button("", kit.dispatch({ kind = "phone_nav", action = "search" }), "phone-search"), {
			accessible_name = "Search",
			icon = "search",
			variant = "ghost",
		}),
		ui.style(ui.button("", kit.dispatch({ kind = "navigate_route", route = { route = "new_run" } }), "phone-new-run"), {
			accessible_name = "New run",
			icon = "plus",
			variant = "ghost",
		}),
	}, "small")
	local primary_row = ui.style(ui.row({leading, actions}), {justify = "between"})
	local secondary: {heiko.Piece} = {}
	if phone.details then
		local details_action = if inspector_drawer ~= nil
			then kit.dispatch({ kind = "open_overlay", id = inspector_drawer })
			else kit.dispatch({ kind = "phone_nav", action = "details" })
		table.insert(secondary, ui.style(ui.button("Details", details_action, "phone-details"), {variant = "ghost"}))
	end
	local run_chrome = if state ~= nil then state.run_chrome else nil
	if run_chrome ~= nil and run_chrome.kind == "ready" then
		local review = run_chrome.review
		if review ~= nil then
			local review_style: heiko.Style = { variant = "secondary" }
			if review.unpushed ~= nil and review.unpushed > 0 then
				review_style.badge = tostring(review.unpushed)
			elseif type(review.stage) == "string" and #review.stage > 0 then
				review_style.badge = review.stage
			end
			table.insert(
				secondary,
				ui.style(
					ui.button("Changes", { kind = "run_header_open_review" }, "run-review-ship"),
					review_style
				)
			)
		end
		if run_chrome.control.kind == "live" then
			table.insert(secondary, ui.style(ui.button("Cancel", { kind = "run_header_cancel", run = run_chrome.run }, "phone-cancel-run"), {variant = "danger"}))
		elseif run_chrome.control.kind == "cancelling" then
			table.insert(secondary, ui.text("Cancelling…"))
		end
	end
	if phone.unsent > 0 then
		table.insert(secondary, ui.button(tostring(phone.unsent) .. " unsent", kit.dispatch({ kind = "phone_nav", action = "outbox" }), "phone-outbox"))
	end
	local header_bar = if #secondary > 0
		then kit.stack({primary_row, ui.row(secondary)}, "small")
		else primary_row

	local tabs: {heiko.Piece} = {}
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
		table.insert(tabs, ui.style(ui.button(name, action, "phone-tab-" .. tab), tab_style))
	end

	local tools: {heiko.Piece} = {
		ui.button("Close menu", kit.dispatch({ kind = "dismiss_overlay", id = DRAWER }), "phone-menu-close"),
		ui.button("More options", kit.dispatch({ kind = "phone_tab", tab = "more" }), "phone-menu-options"),
	}
	local drawer_data: sidebar.View = state.phone_drawer
	local footer: sidebar.View = { revision = drawer_data.revision, groups = { drawer_data.footer }, footer = {} }
	local rows = kit.stack({ sidebar.rows(drawer_data), sidebar.rows(footer) }, "large")
	local menu = ui.with_header(kit.row(tools, "small"), rows)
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
