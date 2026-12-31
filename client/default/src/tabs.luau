--!strict
-- The open apps and runs (ADR 0093).
local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

-- How much of a tab shows: its app, its session, or both.
export type Size = "thing" | "both" | "session"
export type Tab = {
	id: string,
	title: string,
	selected: boolean,
	size: { now: Size, all: { Size } }?,
	kind: { kind: "link", icon: string } | { kind: "run", status: kit.RunWord },
}

-- A crowded strip has room to close only the tab on show.
local CROWDED = 7

local SIZES: { [Size]: string } = { thing = "App only", both = "App and chat", session = "Chat only" }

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

local function sizes(tab: Tab?): heiko.Piece?
	if not tab or not tab.size then return nil end
	local buttons: { heiko.Piece } = {}
	for _, option in tab.size.all do
		local resize = { kind = "tab_resize", tab = tab.id, size = option }
		table.insert(buttons, ui.style(ui.button("", resize, "size-" .. option), {
			variant = "segment", icon = option, selected = option == tab.size.now, accessible_name = SIZES[option],
		}))
	end
	return ui.style(ui.row(buttons), { surface = "segmented", spacing = "none", align = "center" })
end

local function render(tabs: { Tab }): heiko.Piece
	local pieces: { heiko.Piece } = {}
	for _, tab in tabs do
		local style: heiko.Style = { variant = "tab", selected = tab.selected, grow = true }
		if tab.kind.kind == "run" then
			style.mark = tab.kind.status
		else
			style.icon = tab.kind.icon
		end
		local parts = {
			ui.style(ui.button(tab.title, { kind = "tab_open", tab = tab.id }, "open-" .. tab.id), style),
		}
		if tab.selected or #tabs < CROWDED then
			local close = ui.button("×", { kind = "tab_close", tab = tab.id }, "close-" .. tab.id)
			table.insert(parts, ui.style(close, { variant = "ghost", accessible_name = "Close " .. tab.title }))
		end
		table.insert(pieces, ui.style(ui.row(parts), { spacing = "none", align = "center", grow = true, max_width = 200 }))
	end
	local strip = kit.row(pieces, "small")
	local control = sizes(on_show(tabs))
	if not control then return strip end
	return kit.row({ kit.grow(strip), control }, "normal", "center")
end

return table.freeze({ render = render, size = size })
