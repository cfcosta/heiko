--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local registry = require("ui-registry")

local function render(window: heiko.Window, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local settings: any = if state and state.settings then state.settings else window.settings
	local slot = if settings then kit.non_empty(settings.slot) else nil
	local content: heiko.Piece? = nil
	if slot ~= nil then
		for _, section in registry.settings_sections(window) do
			if section.id == slot then
				content = section.render(window, { children = children })
				break
			end
		end
		if content == nil then
			content = children[slot]
		end
	end
	local message = if settings then kit.non_empty(settings.message) else nil
	local body: heiko.Piece = content or ui.text(message or "This settings page is unavailable.")
	if settings and settings.framed then
		return ui.with_header(ui.style(ui.text(settings.title), { text = "heading" }), body)
	end
	return body
end

return table.freeze({ render = render })
