--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local repositories = require("./setup-repos")
local ready = require("./setup-ready")
local accounts = require("./accounts")
local kit = require("./ui-kit")

type Step = { kind: "welcome" | "repos" | "ready" } | { kind: "plugin", package: string, step: string }
type View = {
	current: Step,
	providers: { { step: Step, label: string, disabled: string? } },
	cancel: string?, skip: string?, slot: string?,
}

local function welcome_step(num: string, title: string, desc: string): heiko.Piece
	return ui.style(
		ui.row({
			ui.badge(num, false),
			ui.style(
				ui.stack({
					kit.body(title),
					kit.caption(desc),
				}),
				{ spacing = "none", grow = true }
			),
		}),
		{ spacing = "normal", align = "start", surface = "inset" }
	)
end

local function render(window: heiko.Window, setup_view: View, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local setup_ready: ready.Ready? = window.state.setup_ready
	local setup_repos = window.state.setup_repos
	local compact = window.viewport.width < 720

	local header_items = {kit.heading("Heiko")}
	local cancel = kit.non_empty(setup_view.cancel)
	if cancel then
		table.insert(header_items, ui.style(
			ui.button(cancel, kit.dispatch({ kind = "setup_cancel" }), "setup-cancel"),
			{ variant = "ghost" }
		))
	end
	local header = ui.style(ui.row(header_items), { justify = "between", align = "center" })

	if setup_ready then
		return ui.with_header(header, ready.render(setup_ready, window.virtual_lists["setup-clones"]))
	end
	if setup_repos then
		return ui.with_header(header, repositories.render(setup_repos, window.virtual_lists["setup-repositories"], compact, children))
	end
	if setup_view.current.kind == "welcome" then
		local welcome_column = ui.style(
			ui.stack({
				kit.title("Meet your team"),
				kit.body("Give an agent a job to keep doing. Your team can share work, follow up and build apps you can use here."),
				kit.stack({
					welcome_step("1", "Connect a model", "Sign in with an account for your team to use."),
					welcome_step("2", "Create your first agent", "Choose a name, a responsibility and what the agent can access."),
					welcome_step("3", "Give it work", "Try “Track our customers and remind me who needs a follow-up each morning.”"),
				}, "small"),
				ui.style(
					ui.row({
						ui.style(
							ui.button("Get started", kit.dispatch({kind = "setup_start"}), "get-started"),
							{ variant = "primary" }
						),
					}),
					{ align = "center" }
				),
			}),
			{ max_width = 560, spacing = "large" }
		)
		return ui.with_header(header, kit.stack({ welcome_column }, "none"))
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
					providers.insert(kit.caption(label), label)
				else
					providers.insert(
						ui.style(
							ui.button(choice.label, kit.dispatch({kind = "setup_select", package = step.package, step = step.step}), "setup-provider-" .. step.package .. "-" .. step.step),
							{ selected = selected, variant = "tab" }
						),
						choice.label
					)
				end
			end
		end
	end
	local provider_body = accounts.setup(window, nav, children)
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
		table.insert(step_items, kit.stack(rows, "small"))
	end
	table.insert(step_items, provider_body or ui.text("This setup step is unavailable."))
	local skip_label = kit.non_empty(setup_view.skip)
	local skip: heiko.Piece? = nil
	if skip_label then
		skip = ui.style(
			ui.row({
				ui.style(ui.button(skip_label, kit.dispatch({kind = "setup_skip"}), "setup-skip"), { variant = "ghost" }),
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
	local body = kit.stack({ centered }, "none")
	if skip and compact then
		body = ui.with_footer(body, skip)
	end
	return ui.with_header(header, body)
end

return table.freeze({render = render})
