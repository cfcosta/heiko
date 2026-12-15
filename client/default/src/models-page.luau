--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local openrouter_account = require("openrouter-account")
local google_account = require("google-account")
local chatgpt_account = require("chatgpt-account")
local decide_settings = require("decide-settings")
local KEY = "models-page"

local function model_row(model: heiko.ModelsPageRow, nav: heiko.Navigation): heiko.Piece
	local name = model.label
	-- The name can be shared by distinct models. Identify the choice where it is activated.
	if model.model ~= model.label then
		name ..= " · " .. model.model
	end
	local choose = ui.style(ui.button(name, nav.models_page({ kind = "select", row = model.id }), "select"), { selected = model.active })
	local detail = model.provider
	if model.context ~= "" then
		detail = if detail == "" then model.context .. " context" else detail .. " · " .. model.context .. " context"
	end
	if model.active then
		detail = if detail == "" then "Active model" else detail .. " · Active model"
	end
	return kit.stack({ choose, kit.caption(detail) }, "none")
end

local function render(models: heiko.ModelsPage, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local heading = kit.page_header({
		title = "Models and accounts",
		actions = {
			kit.button("Refresh models", nav.models_page({ kind = "refresh" }), "refresh", "secondary"),
		},
		error = models.error,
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
		viewport = window.virtual_lists[KEY],
		empty = ui.text("No models are available."),
		render_row = function(model: heiko.ModelsPageRow)
			return { id = model.id, content = model_row(model, nav) }
		end,
	})
	local account_pieces: { heiko.Piece } = {}
	if window.chatgpt_account and window.chatgpt_account.placement == "models" then
		table.insert(account_pieces, kit.card({ chatgpt_account.render(window.chatgpt_account, window, nav, children) }))
	end
	if window.openrouter_account and window.openrouter_account.placement == "models" then
		table.insert(account_pieces, kit.card({ openrouter_account.render(window.openrouter_account, nav, children) }))
	end
	if window.google_account and window.google_account.placement == "models" then
		table.insert(account_pieces, kit.card({ google_account.render(window.google_account, window, nav, children) }))
	end
	if window.decide_settings and window.decide_settings.placement == "models" then
		table.insert(account_pieces, kit.card({ decide_settings.render_card(window.decide_settings, nav, children) }))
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
