--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render(view: heiko.Search, navigation: heiko.Navigation): heiko.SearchPalette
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
		table.insert(results, ui.row({
			ui.style(ui.button(row.label, navigation.search({ kind = "open", row = row.id }), "result-" .. row.id), {
				selected = row.id == selected,
			}),
			ui.style(ui.text(row.detail), { text = "caption" }),
		}))
	end
	if #results == 0 then
		table.insert(results, ui.text('No matches for "' .. view.query .. '"'))
	end
	return {
		header = ui.row({
			ui.input("search-query", "Search", "search-query"),
			ui.button("Close", navigation.search({ kind = "close" }), "close-search"),
		}),
		results = ui.stack(results),
		selected = selected,
		previous = previous,
		next = next,
	}
end

return table.freeze({ render = render })
