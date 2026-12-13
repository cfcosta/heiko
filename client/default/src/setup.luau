local heiko = require("heiko")
local ui = heiko.ui
local repositories = require("setup-repos")
local ready = require("setup-ready")
local openrouter_account = require("openrouter-account")
local google_account = require("google-account")
local chatgpt_account = require("chatgpt-account")

local function render(window: heiko.Window, view: heiko.SetupView, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local compact = window.viewport.width < 720
	local progress: {heiko.Piece} = {}
	for index, stage in view.stages do
		local active = view.active_stage == index
		if not compact or active then
			local label = if active then "Current stage: " .. stage else stage
			table.insert(progress, ui.style(ui.text(label), {
				text = "caption",
				tone = if active then "info" else nil,
			}))
		end
	end
	if compact and view.active_stage then
		table.insert(progress, ui.style(ui.text(string.format("%d of %d", view.active_stage, #view.stages)), {text = "caption"}))
	end
	if view.cancel then
		table.insert(progress, ui.button(view.cancel, nav.setup({kind = "cancel"}), "setup-cancel"))
	end
	local header = ui.style(ui.row(progress), {spacing = "large"})
	if window.setup_ready then
		return ui.with_header(header, ready.render(window.setup_ready, window.virtual_lists["setup-clones"], nav, children))
	end
	if window.setup_repos then
		return ui.with_header(header, repositories.render(window.setup_repos, window.virtual_lists["setup-repositories"], nav, children))
	end
	if view.current.kind == "welcome" then
		local welcome = ui.style(ui.stack({
			ui.style(ui.text("Set up heiko"), {text = "heading"}),
			ui.text("Connect a model provider and choose repositories to work in."),
			ui.button("Get started", nav.setup({kind = "start"}), "get-started"),
		}), {spacing = "large"})
		return ui.with_header(header, welcome)
	end
	local providers: {heiko.Piece} = {}
	if #view.providers > 1 then
		for _, choice in view.providers do
			local step = choice.step
			if step.kind == "plugin" then
				local current = view.current
				local selected = current.kind == "plugin" and current.package == step.package and current.step == step.step
				local disabled = choice.disabled
				if disabled then
					table.insert(providers, ui.style(ui.text(choice.label .. " · " .. disabled), {text = "caption"}))
				else
					table.insert(providers, ui.style(ui.button(choice.label, nav.setup({kind = "select", step = step}), "setup-provider-" .. step.package .. "-" .. step.step), {selected = selected}))
				end
			end
		end
	end
	local body: heiko.Piece = ui.text("This setup step is unavailable.")
	if window.openrouter_account and window.openrouter_account.placement == "setup" then
		body = openrouter_account.render(window.openrouter_account, nav, children)
	elseif window.google_account and window.google_account.placement == "setup" then
		body = google_account.render(window.google_account, window, nav, children)
	elseif window.chatgpt_account and window.chatgpt_account.placement == "setup" then
		body = chatgpt_account.render(window.chatgpt_account, window, nav, children)
	elseif view.slot then
		body = children[view.slot] or body
	end
	if #providers > 0 then
		body = ui.with_header(ui.style(ui.row(providers), {spacing = "normal"}), body)
	end
	if view.skip then
		body = ui.with_footer(body, ui.button(view.skip, nav.setup({kind = "skip"}), "setup-skip"))
	end
	return ui.with_header(header, body)
end

return table.freeze({render = render})
