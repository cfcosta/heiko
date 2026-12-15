local heiko = require("heiko")
local ui = heiko.ui
local repositories = require("setup-repos")
local ready = require("setup-ready")
local openrouter_account = require("openrouter-account")
local google_account = require("google-account")
local chatgpt_account = require("chatgpt-account")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function non_empty(value: any): string?
	if type(value) == "string" and #value > 0 then
		return value
	end
	return nil
end

local function render(window: heiko.Window, view: heiko.SetupView, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local setup_view: any = if state and state.setup then state.setup else view
	local setup_ready: any = if state and state.setup_ready then state.setup_ready else window.setup_ready
	local setup_repos: any = if state and state.setup_repos then state.setup_repos else window.setup_repos
	local compact = window.viewport.width < 720
	local progress: {heiko.Piece} = {}
	for index, stage in setup_view.stages do
		local active = setup_view.active_stage == index
		if not compact or active then
			local label = if active then "Current stage: " .. stage else stage
			table.insert(progress, ui.style(ui.text(label), {
				text = "caption",
				tone = if active then "info" else nil,
			}))
		end
	end
	if compact and type(setup_view.active_stage) == "number" then
		local active_stage: number = setup_view.active_stage
		local stage_count: number = #(setup_view.stages :: { string })
		table.insert(progress, ui.style(ui.text(string.format("%d of %d", active_stage, stage_count)), {text = "caption"}))
	end
	local cancel_label = non_empty(setup_view.cancel)
	if cancel_label then
		table.insert(progress, ui.button(cancel_label, dispatch({kind = "setup_cancel"}), "setup-cancel"))
	end
	local header = ui.style(ui.row(progress), {spacing = "large"})
	if setup_ready then
		return ui.with_header(header, ready.render(setup_ready, window.virtual_lists["setup-clones"], nav, children))
	end
	if setup_repos then
		return ui.with_header(header, repositories.render(setup_repos, window.virtual_lists["setup-repositories"], nav, children))
	end
	if setup_view.current.kind == "welcome" then
		local welcome = ui.style(ui.stack({
			ui.style(ui.text("Set up heiko"), {text = "heading"}),
			ui.text("Connect a model provider and choose repositories to work in."),
			ui.button("Get started", dispatch({kind = "setup_start"}), "get-started"),
		}), {spacing = "large"})
		return ui.with_header(header, welcome)
	end
	local providers: {heiko.Piece} = {}
	if #setup_view.providers > 1 then
		for _, choice in setup_view.providers do
			local step = choice.step
			if step.kind == "plugin" then
				local current = setup_view.current
				local selected = current.kind == "plugin" and current.package == step.package and current.step == step.step
				local disabled = non_empty(choice.disabled)
				if disabled then
					table.insert(providers, ui.style(ui.text(choice.label .. " · " .. disabled), {text = "caption"}))
				else
					table.insert(providers, ui.style(ui.button(choice.label, dispatch({kind = "setup_select", package = step.package, step = step.step}), "setup-provider-" .. step.package .. "-" .. step.step), {selected = selected}))
				end
			end
		end
	end
	local body: heiko.Piece = ui.text("This setup step is unavailable.")
	local slot = non_empty(setup_view.slot)
	local openrouter: any = (state and state.openrouter_account) or window.openrouter_account
	local google: any = (state and state.google_account) or window.google_account
	local chatgpt: any = (state and state.chatgpt_account) or window.chatgpt_account
	if openrouter and openrouter.placement == "setup" then
		body = openrouter_account.render(openrouter, nav, children)
	elseif google and google.placement == "setup" then
		body = google_account.render(google, window, nav, children)
	elseif chatgpt and chatgpt.placement == "setup" then
		body = chatgpt_account.render(chatgpt, window, nav, children)
	elseif slot then
		body = children[slot] or body
	end
	if #providers > 0 then
		body = ui.with_header(ui.style(ui.row(providers), {spacing = "normal"}), body)
	end
	local skip_label = non_empty(setup_view.skip)
	if skip_label then
		body = ui.with_footer(body, ui.button(skip_label, dispatch({kind = "setup_skip"}), "setup-skip"))
	end
	return ui.with_header(header, body)
end

return table.freeze({render = render})
