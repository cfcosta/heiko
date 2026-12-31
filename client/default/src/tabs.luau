--!strict
-- The open apps and runs (ADR 0093).
local heiko = require("@heiko")
local ui = heiko.ui
local sidebar = require("./sidebar")

-- How much of a tab shows: its app, its session, or both.
export type Size = "thing" | "both" | "session"
export type Tab = {
	id: string,
	title: string,
	selected: boolean,
	size: { now: Size, all: { Size } }?,
	kind: sidebar.Kind,
}

-- A crowded strip has room to close only the tab on show.
local CROWDED = 7

local SIZES: { [string]: { [Size]: string } } = {
	app = { thing = "App only", both = "App and chat", session = "Chat only" },
	run = { thing = "Changes only", both = "Changes and session", session = "Session only" },
}

local function on_show(tabs: { Tab }?): Tab?
	for _, tab in tabs or {} do
		if tab.selected then return tab end
	end
	return nil
end

local function size(window: heiko.Window): Size?
	local tab = on_show(window.state.tabs)
	return if tab and tab.size then tab.size.now else nil
end

-- A session has a phone's width on a phone, and beside its thing.
local function narrow(window: heiko.Window): boolean
	return window.viewport.width < 720 or size(window) == "both"
end

-- The control that says how much of a tab shows. It stands at the end of
-- the header at the right.
local function sizes(window: heiko.Window): heiko.Piece?
	local tab = on_show(window.state.tabs)
	if not tab or not tab.size then return nil end
	local buttons: { heiko.Piece } = {}
	for _, option in tab.size.all do
		local resize = { kind = "tab_resize", tab = tab.id, size = option }
		table.insert(buttons, ui.style(ui.button("", resize, "size-" .. option), {
			variant = "segment", icon = option, selected = option == tab.size.now, accessible_name = SIZES[tab.kind.kind][option],
		}))
	end
	return ui.style(ui.row(buttons), { surface = "segmented", spacing = "none", align = "center" })
end

local function render(tabs: { Tab }): heiko.Piece
	local pieces: { heiko.Piece } = {}
	for _, tab in tabs do
		local style = sidebar.marked({ selected = tab.selected }, tab.title, tab.kind)
		local parts = {
			ui.style(ui.button(tab.title, { kind = "tab_open", tab = tab.id }, "open-" .. tab.id), style),
		}
		if tab.selected or #tabs < CROWDED then
			local close = ui.button("×", { kind = "tab_close", tab = tab.id }, "close-" .. tab.id)
			table.insert(parts, ui.style(close, { variant = "ghost", accessible_name = "Close " .. tab.title }))
		end
		table.insert(pieces, ui.style(ui.row(parts), {
			surface = "tab", selected = tab.selected, spacing = "none", align = "center", max_width = 220,
		}))
	end
	return ui.style(ui.row(pieces), { surface = "tabs", spacing = "small", align = "end" })
end

-- What is in a tab takes the color of its glyph.
local function tinted(tabs: { Tab }, content: heiko.Piece): heiko.Piece
	local tab = on_show(tabs)
	return if tab and tab.kind.kind == "app" then ui.style(content, { accent = tab.title }) else content
end

return table.freeze({ render = render, sizes = sizes, tinted = tinted, size = size, narrow = narrow })
