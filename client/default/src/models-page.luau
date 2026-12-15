--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local registry = require("ui-registry")
local KEY = "models-page"

local function dispatch(payload: any): heiko.Action
	return payload :: any
end

local function model_row(model: heiko.ModelsPageRow): heiko.Piece
	local name = model.label
	-- The name can be shared by distinct models. Identify the choice where it is activated.
	if model.model ~= model.label then
		name ..= " · " .. model.model
	end
	local choose = ui.style(
		ui.button(name, dispatch({ kind = "models_select", row = model.id }), "select"),
		{ selected = model.active }
	)
	local detail = model.provider
	if type(model.context) == "string" and #model.context > 0 then
		detail = if detail == "" then model.context .. " context" else detail .. " · " .. model.context .. " context"
	end
	if model.active then
		detail = if detail == "" then "Active model" else detail .. " · Active model"
	end
	return kit.stack({ choose, kit.caption(detail) }, "none")
end

local function render(models_arg: heiko.ModelsPage, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local models: heiko.ModelsPage = if state and state.models_page then state.models_page else models_arg
	local heading = kit.page_header({
		title = "Models and accounts",
		actions = {
			kit.button("Refresh models", dispatch({ kind = "models_refresh" }), "refresh", "secondary"),
		},
		error = if type(models.error) == "string" and #models.error > 0 then models.error else nil,
		compact = window.viewport.width < 520,
	})
	local body = kit.virtual_list({
		key = KEY,
		count = models.count,
		revision = models.revision,
		row_height = 60,
		start = models.start,
		rows = models.rows,
		anchor_index = models.anchor_index,
		locate = function(anchor: string): number?
			for index, row in models.rows do
				if row.id == anchor then
					return models.start + index - 1
				end
			end
			return nil
		end,
		viewport = window.virtual_lists[KEY],
		empty = ui.text("No models are available."),
		render_row = function(model: heiko.ModelsPageRow)
			return { id = model.id, content = model_row(model) }
		end,
	})
	local account_pieces: { heiko.Piece } = {}
	local slot_ctx = { navigation = nav, children = children }
	for _, piece in registry.slot("models.accounts", window, slot_ctx) do
		table.insert(account_pieces, kit.card({ piece }))
	end
	for _, piece in registry.slot("models.providers", window, slot_ctx) do
		table.insert(account_pieces, kit.card({ piece }))
	end
	if models.has_accounts then
		local native_accounts = children["native/model-accounts"]
		if native_accounts then
			table.insert(account_pieces, kit.card({ native_accounts }))
		end
	end
	local accounts: heiko.Piece? = nil
	if #account_pieces == 1 then
		accounts = account_pieces[1]
	elseif #account_pieces > 1 then
		accounts = kit.stack(account_pieces, "normal")
	end
	if accounts then
		body = if window.viewport.width >= 1100 then ui.split(accounts, body, 360) else ui.with_header(accounts, body)
	end
	return ui.with_header(heading, body)
end

return table.freeze({ render = render })
