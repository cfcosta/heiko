--!strict

local heiko = require("@heiko")
local sidebar = require("./sidebar")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render(window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local page: sidebar.View = window.state.more
	return ui.with_header(kit.heading("More"), sidebar.rows(page, "more-", "ghost"))
end

return table.freeze({render = render})
