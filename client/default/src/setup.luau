--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local repositories = require("./setup-repos")
local ready = require("./setup-ready")
local connect_model = require("./connect-model")
local kit = require("./ui-kit")

type Step = { kind: "connect" | "repos" | "ready" } | { kind: "plugin", package: string, step: string }
type View = {
	current: Step,
	in_app: boolean, cancel: string?, skip: string?, slot: string?,
}

local function render(window: heiko.Window, setup_view: View, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local setup_ready: ready.Ready? = window.state.setup_ready
	local setup_repos = window.state.setup_repos
	local compact = window.viewport.width < 720

	local connect: connect_model.View? = window.state.connect
	if setup_view.current.kind == "connect" then
		if connect then return connect_model.render(connect, window, nav, children) end
		return kit.empty_state("This setup step is unavailable.")
	end

	local cancel = kit.non_empty(setup_view.cancel)
	local leave: heiko.Piece? = if cancel
		then kit.button(cancel, kit.dispatch({ kind = "setup_cancel" }), "setup-cancel", "ghost")
		else nil

	if setup_ready then
		return ready.render(setup_ready, window.virtual_lists["setup-clones"], compact)
	end
	if setup_repos then
		return repositories.render(setup_repos, window.virtual_lists["setup-repositories"], compact, children, leave)
	end
	local slot = kit.non_empty(setup_view.slot)
	local provider_body: heiko.Piece? = if slot then children[slot] else nil
	local step_items: { heiko.Piece } = {}
	table.insert(step_items, provider_body or kit.empty_state("This setup step is unavailable."))
	local skip_label = kit.non_empty(setup_view.skip)
	local skip: heiko.Piece? = nil
	if skip_label then
		skip = ui.style(
			ui.row({
				kit.button(skip_label, kit.dispatch({kind = "setup_skip"}), "setup-skip", "ghost"),
			}),
			{ align = "center" }
		)
	end
	if compact and leave then
		skip = leave
	end
	-- The page does not scroll: on a phone a tall step would push the way
	-- out below the screen, so it stays in a footer there.
	if skip and not compact then
		table.insert(step_items, skip)
	end
	local centered = ui.style(ui.stack(step_items), { max_width = 580, spacing = "normal" })
	local body = kit.stack({ centered }, "none")
	if skip and compact then
		body = ui.with_footer(body, skip)
	end
	-- The bar of a phone already says where this is.
	if setup_view.in_app and not compact then
		local bar: { heiko.Piece } = { kit.heading("Add a repository") }
		if leave then table.insert(bar, leave) end
		return ui.with_header(kit.between(bar, "normal", "center"), body)
	end
	return body
end

return table.freeze({render = render})
