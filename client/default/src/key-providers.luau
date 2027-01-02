--!strict

--- The providers and servers in use, as a card of the Models screen.

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

type View = {
	editable: boolean,
	connected: { { id: string, name: string, models: number, address: string? } },
}

local function models(count: number): string
	return tostring(count) .. (if count == 1 then " model" else " models")
end

local function render(view: View): heiko.Piece?
	if #view.connected == 0 and not view.editable then return nil end
	local items: { heiko.Piece } = { kit.heading("Keys and servers") }
	if #view.connected == 0 then
		table.insert(items, kit.caption("Use models from any provider with an API key, or from a server you run."))
	end
	for _, one in view.connected do
		local about = ui.style(ui.stack({
			kit.body(one.name),
			kit.caption((if one.address then one.address .. " · " else "") .. models(one.models)),
		}), { spacing = "none", grow = true })
		table.insert(items, kit.row(if view.editable
			then {
				about,
				ui.style(ui.button("Remove", kit.dispatch({ kind = "connect_remove", id = one.id }), "provider-remove-" .. one.id),
					{ variant = "ghost", accessible_name = "Remove " .. one.name }),
			}
			else { about }, "small", "center"))
	end
	if view.editable then
		table.insert(items, kit.action_row({
			kit.button("Add a provider", kit.dispatch({ kind = "navigate_route", route = { route = "connect" } }), "add-provider", "secondary"),
		}))
	end
	return kit.stack(items, "small")
end

return table.freeze({ render = render })
