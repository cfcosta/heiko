--!strict

local heiko = require("heiko")
local ui = heiko.ui
local repositories = require("setup-repos")
local ready = require("setup-ready")
local registry = require("ui-registry")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function non_empty(value: any): string?
	if type(value) == "string" and #value > 0 then
		return value
	end
	return nil
end

local function welcome_step(num: string, title: string, desc: string): heiko.Piece
	return ui.style(
		ui.row({
			ui.badge(num, false),
			ui.style(
				ui.stack({
					ui.style(ui.text(title), { text = "body" }),
					ui.style(ui.text(desc), { text = "caption" }),
				}),
				{ spacing = "none", grow = true }
			),
		}),
		{ spacing = "normal", align = "start", surface = "inset" }
	)
end

local function render(window: heiko.Window, view: heiko.SetupView, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local state: any = (window :: any).state
	local setup_view: any = if state and state.setup then state.setup else view
	local setup_ready: any = if state and state.setup_ready then state.setup_ready else window.setup_ready
	local setup_repos: any = if state and state.setup_repos then state.setup_repos else window.setup_repos
	local compact = window.viewport.width < 720

	local active_stage_name: string? = nil
	local progress: {heiko.Piece} = {}
	for index, stage in setup_view.stages do
		local active = setup_view.active_stage == index
		if active then
			active_stage_name = stage
		end
		if not compact or active then
			table.insert(
				progress,
				ui.style(
					ui.row({
						ui.badge(tostring(index), active),
						ui.style(ui.text(stage), {
							text = if active then "body" else "caption",
						}),
					}),
					{ spacing = "small", align = "center" }
				)
			)
		end
	end
	if compact and type(setup_view.active_stage) == "number" then
		local active_stage: number = setup_view.active_stage
		local stage_count: number = #(setup_view.stages :: { string })
		table.insert(progress, ui.style(ui.text(string.format("%d of %d", active_stage, stage_count)), {text = "caption"}))
	end
	local cancel_label = non_empty(setup_view.cancel)
	if cancel_label then
		table.insert(progress, ui.style(ui.button(cancel_label, dispatch({kind = "setup_cancel"}), "setup-cancel"), { variant = "ghost" }))
	end

	local brand_parts: { heiko.Piece } = {
		ui.style(ui.text("heiko"), { text = "heading" }),
		ui.style(ui.text("Setup"), { text = "caption" }),
	}
	if active_stage_name ~= nil then
		table.insert(brand_parts, ui.style(ui.text("/"), { text = "caption" }))
		table.insert(brand_parts, ui.style(ui.text(active_stage_name), { text = "body" }))
	end
	local header = ui.style(
		ui.row({
			ui.style(ui.row(brand_parts), { spacing = "small", align = "center" }),
			ui.style(ui.row(progress), { spacing = "normal", align = "center" }),
		}),
		{ justify = "between", align = "center", spacing = "normal" }
	)

	if setup_ready then
		return ui.with_header(header, ready.render(setup_ready, window.virtual_lists["setup-clones"], nav, children))
	end
	if setup_repos then
		return ui.with_header(header, repositories.render(setup_repos, window.virtual_lists["setup-repositories"], nav, children))
	end
	if setup_view.current.kind == "welcome" then
		local welcome_column = ui.style(
			ui.stack({
				ui.style(ui.text("Coding agents on your repositories"), { text = "title" }),
				ui.style(
					ui.text("heiko runs agents on the repositories you choose. Every turn is a change you can go back to, fork or compare."),
					{ text = "body" }
				),
				ui.style(
					ui.stack({
						ui.style(
							ui.row({
								ui.style(ui.text("Three steps"), { text = "caption" }),
								ui.style(ui.text("about a minute"), { text = "caption" }),
							}),
							{ justify = "between", align = "center" }
						),
						ui.style(
							ui.stack({
								welcome_step("1", "Connect a provider", "Runs use your configured model plan."),
								welcome_step("2", "Connect a forge", "Clone what you pick, open pull requests."),
								welcome_step("3", "Pick repositories", "Cloned into heiko's storage, with every turn versioned."),
							}),
							{ surface = "card", spacing = "none" }
						),
					}),
					{ spacing = "small" }
				),
				ui.style(
					ui.row({
						ui.style(
							ui.button("Get started", dispatch({kind = "setup_start"}), "get-started"),
							{ variant = "primary" }
						),
					}),
					{ align = "center" }
				),
			}),
			{ max_width = 560, spacing = "large" }
		)
		return ui.with_header(header, ui.style(ui.stack({ welcome_column }), { spacing = "none" }))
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
					table.insert(
						providers,
						ui.style(
							ui.button(choice.label, dispatch({kind = "setup_select", package = step.package, step = step.step}), "setup-provider-" .. step.package .. "-" .. step.step),
							{ selected = selected, variant = "tab" }
						)
					)
				end
			end
		end
	end
	local provider_body: heiko.Piece? = nil
	local slot_ctx = { navigation = nav, children = children }
	for _, item in registry.slot_items("setup.provider", window) do
		local piece = item.render(window, slot_ctx)
		if piece ~= nil then
			provider_body = piece
			break
		end
	end
	if provider_body == nil then
		for _, item in registry.slot_items("setup.providers", window) do
			local piece = item.render(window, slot_ctx)
			if piece ~= nil then
				provider_body = piece
				break
			end
		end
	end
	local slot = non_empty(setup_view.slot)
	if provider_body == nil and slot then
		provider_body = children[slot]
	end
	local step_items: { heiko.Piece } = {}
	if #providers > 0 then
		table.insert(step_items, ui.style(ui.row(providers), { spacing = "small", align = "center" }))
	end
	table.insert(step_items, provider_body or ui.text("This setup step is unavailable."))
	local skip_label = non_empty(setup_view.skip)
	if skip_label then
		table.insert(
			step_items,
			ui.style(
				ui.row({
					ui.style(ui.button(skip_label, dispatch({kind = "setup_skip"}), "setup-skip"), { variant = "ghost" }),
				}),
				{ align = "center" }
			)
		)
	end
	local centered = ui.style(ui.stack(step_items), { max_width = 580, spacing = "normal" })
	return ui.with_header(header, ui.style(ui.stack({ centered }), { spacing = "none" }))
end

return table.freeze({render = render})
