--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

export type Search = { query: string, selected: string?, rows: { { id: string, label: string, detail: string } } }

local function render(view: Search, navigation: heiko.Navigation, compact: boolean?): heiko.SearchPalette
	local index: number? = nil
	local selected = view.selected
	if selected then
		for i, row in view.rows do
			if row.id == selected then
				index = i
				break
			end
		end
	elseif #view.rows > 0 then
		index = 1
	end
	local previous, next = nil, nil
	if index then
		selected = view.rows[index].id
		previous = view.rows[math.max(1, index - 1)].id
		next = view.rows[math.min(#view.rows, index + 1)].id
	else
		selected = nil
		if #view.rows > 0 then
			previous = view.rows[#view.rows].id
			next = view.rows[1].id
		end
	end
	local results: {heiko.Piece} = {}
	for _, row in view.rows do
		local row_btn = ui.style(
			ui.button(row.label, navigation.search({ kind = "open", row = row.id }), "result-" .. row.id),
			{
				variant = "ghost",
				selected = row.id == selected,
				grow = true,
			}
		)
		local row_items: {heiko.Piece} = { row_btn }
		if #row.detail > 0 then
			table.insert(row_items, kit.caption(row.detail))
		end
		table.insert(
			results,
			ui.style(ui.row(row_items), { justify = "between", align = "center", spacing = "normal" })
		)
	end
	if #results == 0 then
		table.insert(results, kit.caption('No matches for "' .. view.query .. '"'))
	end
	local close_style: heiko.Style = { variant = "ghost" }
	if not compact then
		close_style.kbd = "esc"
	end
	return {
		header = ui.style(
			ui.row({
				ui.style(ui.stack({ ui.input("search-query", "Search", "search-query") }), { grow = true }),
				ui.style(ui.button("Close", navigation.search({ kind = "close" }), "close-search"), close_style),
			}),
			{ spacing = "small", align = "center" }
		),
		results = kit.stack(results, "none"),
		selected = selected,
		previous = previous,
		next = next,
	}
end

return table.freeze({ render = render })
