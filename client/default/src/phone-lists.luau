--!strict

local heiko = require("@heiko")
local sidebar = require("./sidebar")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render(window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local state = window.state
	local list: { kind: "runs" | "more", page: sidebar.View } = state.phone_list
	local runs = list.kind == "runs"
	local phone = state.phone_navigation ~= nil
    local title = kit.heading(if runs then (if phone then "Runs" else "Conversations") else (if phone then "More" else "Tools and settings"))
	if list.page.count == 0 then
		return ui.stack({title, ui.text(if runs then "No conversations yet" else "No tools available")})
	end
	local key = if runs then "phone-runs" else "phone-more"
	return ui.with_header(title, sidebar.rows(list.page, window.virtual_lists[key], key, 48))
end

return table.freeze({render = render})
