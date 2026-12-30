--!strict

local heiko = require("@heiko")
local sidebar = require("./sidebar")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render(window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local page: sidebar.View = window.state.more
	local compact = window.state.phone_navigation ~= nil
	local title = kit.heading(if compact then "More" else "Tools and settings")
	return ui.with_header(title, sidebar.rows(page, window.virtual_lists["phone-more"], "phone-more", 48, compact))
end

return table.freeze({render = render})
