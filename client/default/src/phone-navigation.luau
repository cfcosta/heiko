--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local sidebar = require("./sidebar")
local ui = heiko.ui
local DRAWER = "phone-drawer"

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
		then ui.style(ui.button(phone.title, kit.dispatch({ kind = "back" }), "phone-back"), {
			accessible_name = "Back",
			icon = "back",
			variant = "ghost",
		})
		else ui.style(ui.button(project_name .. " ▾", kit.dispatch({ kind = "open_overlay", id = DRAWER }), "phone-menu"), {
			accessible_name = "Menu",
			mark = "project-filled:" .. initials(project_name),
			variant = "ghost",
		})
	local actions = kit.row({
		ui.style(ui.button("", kit.dispatch({ kind = "phone_nav", action = "search" }), "phone-search"), {
			accessible_name = "Search",
			icon = "search",
			variant = "ghost",
		}),
		ui.style(ui.button("", kit.dispatch({ kind = "navigate", route = "new_run" }), "phone-new-run"), {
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
	if run_chrome ~= nil and run_chrome.available then
		local review = run_chrome.review
		if review ~= nil then
			local push_style: heiko.Style = { variant = "primary" }
			if review.unpushed ~= nil and review.unpushed > 0 then
				push_style.badge = tostring(review.unpushed)
			elseif type(review.stage) == "string" and #review.stage > 0 then
				push_style.badge = review.stage
			end
			table.insert(
				secondary,
				ui.style(
					ui.button("Push", { kind = "run_header_open_review" }, "run-review-ship"),
					push_style
				)
			)
		end
		table.insert(
			secondary,
			ui.style(
				ui.button("Fork", { kind = "run_header_fork" }, "btn-fork"),
				{ variant = "ghost" }
			)
		)
	end
	if phone.cancellation == "available" then
		table.insert(secondary, ui.style(ui.button("Cancel", kit.dispatch({ kind = "phone_nav", action = "cancel_run" }), "phone-cancel-run"), {variant = "danger"}))
	elseif phone.cancellation == "pending" then
		table.insert(secondary, ui.text("Cancelling…"))
	end
	if phone.unsent > 0 then
		table.insert(secondary, ui.button(tostring(phone.unsent) .. " unsent", kit.dispatch({ kind = "phone_nav", action = "outbox" }), "phone-outbox"))
	end
	local header_bar = if #secondary > 0
		then kit.stack({primary_row, ui.row(secondary)}, "small")
		else primary_row

	local tabs: {heiko.Piece} = {}
	local labels: {heiko.Tab} = {"inbox", "issues", "runs", "more"}
	for _, tab in labels do
		local name = string.upper(string.sub(tab, 1, 1)) .. string.sub(tab, 2)
		local action = if tab == "more"
			then kit.dispatch({ kind = "open_overlay", id = DRAWER })
			else kit.dispatch({ kind = "phone_tab", tab = tab })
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
		ui.button("Close menu", kit.dispatch({ kind = "dismiss_overlay", id = DRAWER }), "phone-menu-close"),
		ui.button("More options", kit.dispatch({ kind = "phone_tab", tab = "more" }), "phone-menu-options"),
	}
	if picker then
		table.insert(tools, picker)
	end
	local drawer_data: heiko.Sidebar = assert((state and state.phone_drawer) or window.phone_drawer)
	local rows = sidebar.rows(drawer_data, window.virtual_lists["phone-sidebar"], sidebar.dispatch(true), "phone-sidebar", 48)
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
