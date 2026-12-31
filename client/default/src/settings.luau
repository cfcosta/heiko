--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

export type SettingsState = {
	can_go_back: boolean,
	title: string,
	framed: boolean,
	slot: string?,
	message: string?,
}

local function render(settings: SettingsState, children: heiko.RootChildren): heiko.Piece
	local slot = kit.non_empty(settings.slot)
	local content = if slot then children[slot] else nil
	local body = content or ui.text(kit.non_empty(settings.message) or "This settings page is unavailable.")
	local header: { heiko.Piece } = {}
	if settings.can_go_back then
		table.insert(header, ui.style(
			ui.button("Back", kit.dispatch({ kind = "back" }), "plugin-page-back"),
			{ variant = "icon", icon = "back", accessible_name = "Back" }
		))
	end
	if settings.framed then
		table.insert(header, kit.heading(settings.title))
	end
	return if #header == 0 then body else ui.with_header(kit.row(header, "small", "center"), body)
end

return table.freeze({ render = render })
