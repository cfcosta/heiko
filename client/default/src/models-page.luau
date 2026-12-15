--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local openrouter_account = require("openrouter-account")
local google_account = require("google-account")
local chatgpt_account = require("chatgpt-account")
local decide_settings = require("decide-settings")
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
	local chatgpt = if state and state.chatgpt_account then state.chatgpt_account else window.chatgpt_account
	if chatgpt and chatgpt.placement == "models" then
		table.insert(account_pieces, kit.card({ chatgpt_account.render(chatgpt, window, nav, children) }))
	end
	local openrouter = if state and state.openrouter_account then state.openrouter_account else window.openrouter_account
	if openrouter and openrouter.placement == "models" then
		table.insert(account_pieces, kit.card({ openrouter_account.render(openrouter, nav, children) }))
	end
	local google = if state and state.google_account then state.google_account else window.google_account
	if google and google.placement == "models" then
		table.insert(account_pieces, kit.card({ google_account.render(google, window, nav, children) }))
	end
	local decide = if state and state.decide_settings then state.decide_settings else window.decide_settings
	if decide and decide.placement == "models" then
		table.insert(account_pieces, kit.card({ decide_settings.render_card(decide, nav, children) }))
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
