--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")

type Placement = { kind: "accounts", title: string } | { kind: "detail", compact: boolean }

local function render(selector: heiko.ModelSelector, placement: Placement): heiko.Piece
	local target = selector.target
	local key = if target.kind == "app" then "app" else "plugin:" .. target.plugin
	local options: { kit.SelectOption } = {}
	for index, option in selector.options or {} do
		local choice = option.choice
		local suffix = if not choice then (if target.kind == "app" then "auto" else "app_default")
			elseif choice.kind == "model" then "model-" .. choice.model
			else "off"
		table.insert(options, {
			key = key .. "-" .. tostring(index) .. "-" .. suffix,
			label = option.label,
			detail = option.detail,
			selected = option.selected,
			action = if choice then kit.dispatch({ kind = "models_set_inference", target = target, choice = choice })
				else kit.dispatch({ kind = "models_reset_inference", target = target }),
		})
	end
	return kit.select({
		title = if placement.kind == "detail" then "Model" else placement.title,
		description = if placement.kind == "detail" then "Uses the background model by default"
			elseif target.kind == "app" then "Used by plugins unless you choose another model below"
			else nil,
		current_label = selector.current_label,
		open = selector.options ~= nil,
		toggle_action = kit.dispatch({ kind = "models_toggle_selector", target = target }),
		key = key,
		compact = placement.kind == "accounts" or placement.compact,
		heading = placement.kind == "detail",
		options = options,
	})
end

return table.freeze({ render = render })
