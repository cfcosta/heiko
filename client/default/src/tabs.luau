--!strict
-- The open apps and runs (ADR 0093).
local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

export type Tab = {
	id: string,
	title: string,
	selected: boolean,
	kind: { kind: "link", icon: string } | { kind: "run", status: kit.RunWord },
}

-- A crowded strip has room to close only the tab on show.
local CROWDED = 7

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
	return kit.row(pieces, "small")
end

return table.freeze({ render = render })
