--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local registry = require("ui-registry")

local function render(window: heiko.Window, children: heiko.RootChildren, navigation: heiko.Navigation?): heiko.Piece
	local state: any = (window :: any).state
	local settings: any = if state and state.settings then state.settings else window.settings
	local slot = if settings then kit.non_empty(settings.slot) else nil
	local ctx = { navigation = navigation, children = children }
	local content: heiko.Piece? = nil
	if slot ~= nil then
		for _, section in registry.settings_sections(window) do
			if section.id == slot then
				content = section.render(window, ctx)
				break
			end
		end
		if content == nil then
			content = children[slot]
		end
	else
		local rendered: { heiko.Piece } = {}
		for _, section in registry.settings_sections(window) do
			local piece = section.render(window, ctx)
			if piece ~= nil then
				table.insert(rendered, kit.section(section.title, { piece }))
			end
		end
		for _, extra in registry.slot("settings.sections", window, ctx) do
			table.insert(rendered, extra)
		end
		if #rendered == 1 then
			content = rendered[1]
		elseif #rendered > 1 then
			content = kit.stack(rendered, "normal")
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
