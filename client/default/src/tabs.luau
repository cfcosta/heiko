--!strict
-- The open apps and runs (ADR 0093).
local heiko = require("@heiko")
local ui = heiko.ui
local sidebar = require("./sidebar")
local kit = require("./ui-kit")

-- How much of a tab shows: its app, its session, or both.
export type Size = "thing" | "both" | "session"
export type Tab = {
	id: string,
	-- The row of the sidebar that leads to the same thing.
	row: string,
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

-- A phone has the room for words and not for both halves.
local HALVES: { [string]: { [Size]: string } } = {
	app = { thing = "App", session = "Chat" },
	run = { thing = "Changes", session = "Session" },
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
-- the header at the right, and under the title on a phone.
local function sizes(window: heiko.Window): heiko.Piece?
	local tab = on_show(window.state.tabs)
	if not tab or not tab.size then return nil end
	local buttons: { heiko.Piece } = {}
	for _, option in tab.size.all do
		local resize = { kind = "tab_resize", tab = tab.id, size = option }
		local selected = option == tab.size.now
		local name = SIZES[tab.kind.kind][option]
		local phone = window.state.phone_navigation ~= nil
		table.insert(buttons, ui.style(ui.button(if phone then HALVES[tab.kind.kind][option] else "", resize, "size-" .. option), {
			variant = "segment", icon = if phone then nil else option, selected = selected, accessible_name = name,
		}))
	end
	return ui.style(ui.row(buttons), { surface = "segmented", spacing = "none", align = "center" })
end

-- The menu of a phone lists the tabs first, and nothing twice.
local function without_tabs(menu: sidebar.View, tabs: { Tab }): sidebar.View
	local open: { [string]: boolean } = {}
	for _, tab in tabs do open[tab.row] = true end
	local groups = {}
	for _, group in menu.groups do
		local kept = {}
		for _, row in group do
			if not open[row.id] then table.insert(kept, row) end
		end
		if #kept > 0 then table.insert(groups, kept) end
	end
	return { revision = menu.revision, groups = groups, footer = menu.footer }
end

local function rows(tabs: { Tab }): heiko.Piece
	local pieces: { heiko.Piece } = {}
	for _, tab in tabs do
		local style = sidebar.marked({ selected = tab.selected, grow = true, variant = "ghost" }, tab.title, tab.kind)
		local close = ui.button("×", { kind = "tab_close", tab = tab.id }, "close-" .. tab.id)
		table.insert(pieces, kit.row({
			ui.style(ui.button(tab.title, { kind = "tab_open", tab = tab.id }, "open-" .. tab.id), style),
			ui.style(close, { variant = "ghost", accessible_name = "Close " .. tab.title }),
		}, "small", "center"))
	end
	return kit.stack(pieces, "none")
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

return table.freeze({ render = render, rows = rows, without_tabs = without_tabs, sizes = sizes, tinted = tinted, size = size, narrow = narrow })
