--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local registry = require("ui-registry")
local KEY = "models-page"

local function model_row(model: heiko.ModelsPageRow): heiko.Piece
	local name = model.label
	-- The name can be shared by distinct models. Identify the choice where it is activated.
	if model.model ~= model.label then
		name ..= " · " .. model.model
	end
	local choose = ui.style(
		ui.button(name, kit.dispatch({ kind = "models_select", row = model.id }), "select"),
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

local function render_picker_options(
	options: { any },
	key_prefix: string,
	make_action: (option: any) -> heiko.Action
): heiko.Piece
	local items: { heiko.Piece } = {}
	for index, option in ipairs(options) do
		local label = option.label
		if type(option.detail) == "string" and #option.detail > 0 then
			label ..= " · " .. option.detail
		end
		local key = key_prefix .. "-" .. tostring(index) .. "-" .. tostring(option.kind)
		if type(option.model) == "string" then
			key ..= "-" .. option.model
		end
		table.insert(
			items,
			ui.style(
				ui.button(label, make_action(option), key),
				{
					variant = "ghost",
					selected = option.selected == true,
					accessible_name = option.label,
				}
			)
		)
	end
	return ui.style(ui.stack(items), { surface = "inset", spacing = "none" })
end

local function render_selector_row(
	title: string,
	subtitle: string?,
	target: string,
	selector: any,
	compact: boolean,
	make_action: (option: any) -> heiko.Action
): heiko.Piece
	local trigger_label = if selector.open then selector.current_label .. " ▴" else selector.current_label .. " ▾"
	local trigger = ui.style(
		ui.button(trigger_label, dispatch({ kind = "models_toggle_selector", target = target }), "toggle-" .. target),
		{
			variant = "secondary",
			selected = selector.open == true,
			accessible_name = title .. ": " .. selector.current_label,
		}
	)
	local label_col: heiko.Piece = if type(subtitle) == "string" and #subtitle > 0
		then ui.style(
			ui.stack({
				ui.style(ui.text(title), { text = "body" }),
				ui.style(ui.text(subtitle), { text = "caption" }),
			}),
			{ spacing = "none", grow = true }
		)
		else ui.style(ui.text(title), { text = "body", grow = true })
	local header = if compact
		then ui.style(ui.stack({ label_col, trigger }), { spacing = "small" })
		else ui.style(ui.row({ label_col, trigger }), { justify = "between", align = "center", spacing = "normal" })
	if selector.open and type(selector.options) == "table" and #selector.options > 0 then
		return ui.style(
			ui.stack({
				header,
				render_picker_options(selector.options, target, make_action),
			}),
			{ spacing = "small" }
		)
	end
	return header
end

local function render_app_and_plugin_models(models: any, compact: boolean): heiko.Piece?
	local app_model = models.app_model
	if type(app_model) ~= "table" then
		return nil
	end
	local items: { heiko.Piece } = {
		ui.style(ui.text("App & plugin models"), { text = "heading" }),
		render_selector_row(
			"App / background model",
			"Used by background jobs and plugins unless overridden",
			"app",
			app_model,
			compact,
			function(option: any)
				return dispatch({
					kind = "models_set_app_model",
					choice = option.kind,
					model = option.model,
				})
			end
		),
	}
	local plugins = models.plugin_models
	if type(plugins) == "table" and #plugins > 0 then
		for _, plugin_sel in ipairs(plugins) do
			table.insert(
				items,
				render_selector_row(
					plugin_sel.title,
					plugin_sel.plugin,
					"plugin:" .. plugin_sel.plugin,
					plugin_sel,
					compact,
					function(option: any)
						return dispatch({
							kind = "models_set_plugin_model",
							plugin = plugin_sel.plugin,
							choice = option.kind,
							model = option.model,
						})
					end
				)
			)
		end
	end
	return kit.card({ ui.style(ui.stack(items), { spacing = "small" }) })
end

local function render(models_arg: heiko.ModelsPage, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local models: heiko.ModelsPage = if state and state.models_page then state.models_page else models_arg
	local compact = window.viewport.width < 520
	local heading = kit.page_header({
		title = "Models and accounts",
		actions = {
			kit.button("Refresh models", kit.dispatch({ kind = "models_refresh" }), "refresh", "secondary"),
		},
		error = if type(models.error) == "string" and #models.error > 0 then models.error else nil,
		compact = compact,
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
	local app_and_plugins = render_app_and_plugin_models(models, compact)
	if app_and_plugins then
		table.insert(account_pieces, app_and_plugins)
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
