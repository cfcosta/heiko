--!strict

local heiko = require("heiko")
local ui = heiko.ui
local repositories = require("setup-repos")
local ready = require("setup-ready")
local registry = require("ui-registry")
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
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
		-- A phone header has no room for the stepper: the brand names the
		-- active stage and the count below places it.
		if not compact then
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
	local cancel_label = kit.non_empty(setup_view.cancel)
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

	-- A row does not wrap: provider tabs that do not fit the column continue
	-- on the next row. Widths are estimated from the label.
	local tab_room = math.min(580, window.viewport.width - 64)
	local provider_rows: { { heiko.Piece } } = {}
	local row_width = 0
	local providers = {
		insert = function(piece: heiko.Piece, label: string)
			local width = #label * 8 + 24
			local last = provider_rows[#provider_rows]
			if last == nil or row_width + width > tab_room then
				last = {}
				table.insert(provider_rows, last)
				row_width = 0
			end
			table.insert(last, piece)
			row_width += width
		end,
	}
	if #setup_view.providers > 1 then
		for _, choice in setup_view.providers do
			local step = choice.step
			if step.kind == "plugin" then
				local current = setup_view.current
				local selected = current.kind == "plugin" and current.package == step.package and current.step == step.step
				local disabled = kit.non_empty(choice.disabled)
				if disabled then
					local label = choice.label .. " · " .. disabled
					providers.insert(ui.style(ui.text(label), {text = "caption"}), label)
				else
					providers.insert(
						ui.style(
							ui.button(choice.label, dispatch({kind = "setup_select", package = step.package, step = step.step}), "setup-provider-" .. step.package .. "-" .. step.step),
							{ selected = selected, variant = "tab" }
						),
						choice.label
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
	local slot = kit.non_empty(setup_view.slot)
	if provider_body == nil and slot then
		provider_body = children[slot]
	end
	local step_items: { heiko.Piece } = {}
	if #provider_rows == 1 then
		table.insert(step_items, ui.style(ui.row(provider_rows[1]), { spacing = "small", align = "center" }))
	elseif #provider_rows > 1 then
		local rows: { heiko.Piece } = {}
		for _, row in provider_rows do
			table.insert(rows, ui.style(ui.row(row), { spacing = "small", align = "center" }))
		end
		table.insert(step_items, ui.style(ui.stack(rows), { spacing = "small" }))
	end
	table.insert(step_items, provider_body or ui.text("This setup step is unavailable."))
	local skip_label = kit.non_empty(setup_view.skip)
	local skip: heiko.Piece? = nil
	if skip_label then
		skip = ui.style(
			ui.row({
				ui.style(ui.button(skip_label, dispatch({kind = "setup_skip"}), "setup-skip"), { variant = "ghost" }),
			}),
			{ align = "center" }
		)
	end
	-- The page does not scroll: on a phone a tall step would push the skip
	-- action below the screen, so it stays in a footer there.
	if skip and not compact then
		table.insert(step_items, skip)
	end
	local centered = ui.style(ui.stack(step_items), { max_width = 580, spacing = "normal" })
	local body = ui.style(ui.stack({ centered }), { spacing = "none" })
	if skip and compact then
		body = ui.with_footer(body, skip)
	end
	return ui.with_header(header, body)
end

return table.freeze({render = render})
