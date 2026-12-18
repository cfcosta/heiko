--!strict

local heiko = require("@heiko")
local sidebar = require("./sidebar")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render(window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local state = (window :: any).state
	local list = assert(state and state.phone_list)
	local runs = list.kind == "runs"
	local title = kit.heading(if runs then "Runs" else "More")
	if list.page.count == 0 then
		return ui.stack({title, ui.text("No runs in this project")})
	end
	local key = if runs then "phone-runs" else "phone-more"
	return ui.with_header(title, sidebar.rows(list.page, window.virtual_lists[key], sidebar.dispatch(true), key, 48))
end

return table.freeze({render = render})
