--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local registry = require("./ui-registry")

export type SettingsState = {
	can_go_back: boolean,
	title: string,
	framed: boolean,
	slot: string?,
	message: string?,
}

type SettingsWindowState = {
	settings: SettingsState?,
}

type WindowWithSettings = {
	state: SettingsWindowState?,
	settings: SettingsState?,
}

local function resolve_settings(window: heiko.Window): SettingsState?
	local typed = (window :: unknown) :: WindowWithSettings
	local state = typed.state
	return if state ~= nil and state.settings ~= nil then state.settings else typed.settings
end

local function render(window: heiko.Window, children: heiko.RootChildren, navigation: heiko.Navigation?): heiko.Piece
	local settings = resolve_settings(window)
	local slot: string? = if settings ~= nil then kit.non_empty(settings.slot) else nil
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
	local message: string? = if settings ~= nil then kit.non_empty(settings.message) else nil
	local body: heiko.Piece = if content ~= nil
		then content
		else ui.text(if message ~= nil then message else "This settings page is unavailable.")
	if settings == nil then
		return body
	end
	local header: { heiko.Piece } = {}
	if settings.can_go_back then
		table.insert(header, ui.button("Back", kit.dispatch({ kind = "back" }), "plugin-page-back"))
	end
	if settings.framed then
		table.insert(header, kit.heading(settings.title))
	end
	return if #header == 0 then body else ui.with_header(kit.row(header, "normal"), body)
end

return table.freeze({ render = render })
