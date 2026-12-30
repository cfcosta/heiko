local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local direnv_contributions = require("./direnv-contributions")
local agent_panel = require("./agent-panel")
local mcp_contributions = require("./mcp-contributions")

export type Chrome = { kind: "unavailable" } | {
	kind: "ready", run: string, owner: string, title: string, control: heiko.RunControls,
	review: { stage: string, unpushed: number }?, alert: { title: string, message: string }?,
}

local function render(
	chrome: Chrome,
	window: heiko.Window,
	navigation: heiko.Navigation,
	body: heiko.Piece,
	children: heiko.RootChildren,
	details_toggle: heiko.Piece?
): heiko.Piece
	if chrome.kind == "unavailable" then
		return {
			piece = "stack",
			key = "run-header",
			children = {
				kit.heading("Run not found"),
				kit.body("Select a run from the sidebar or start a new run."),
				ui.button("Back", { kind = "back" }, "run-missing-back"),
			},
		}
	end

	local compact = window.viewport.width < 720
	local state = window.state
	local phone_nav = state.phone_navigation
	local phone_chrome = compact and phone_nav ~= nil
	local items: { heiko.Piece } = {}
	if not phone_chrome then
		local title_parts = { kit.caption(chrome.owner), kit.caption("/"), kit.body(chrome.title) }
		local title_block = ui.style(ui.row(title_parts), { align = "center", spacing = "small" })

		local action_parts: { heiko.Piece } = {}
		if details_toggle ~= nil then
			table.insert(action_parts, details_toggle)
		end
		local review = chrome.review
		if review ~= nil then
			local review_style: heiko.Style = { variant = "secondary" }
			if review.unpushed ~= nil and review.unpushed > 0 then
				review_style.badge = tostring(review.unpushed)
			elseif type(review.stage) == "string" and #review.stage > 0 then
				review_style.badge = review.stage
			end
			table.insert(
				action_parts,
				ui.style(
					ui.button("Review", { kind = "run_header_open_review" }, "run-review-ship"),
					review_style
				)
			)
		end
		if chrome.control.kind == "cancelling" then
			table.insert(action_parts, kit.caption("Cancelling…"))
		elseif chrome.control.kind == "live" then
			table.insert(
				action_parts,
				ui.style(
					ui.button("Cancel the run", { kind = "run_header_cancel", run = chrome.run }, "run-stop-btn"),
					{ variant = "ghost" }
				)
			)
		end

		if compact then
			table.insert(items, title_block)
			if #action_parts > 0 then
				table.insert(items, ui.style(ui.row(action_parts), { align = "center", spacing = "small" }))
			end
		else
			local header_row: { heiko.Piece } = { title_block }
			if #action_parts > 0 then
				table.insert(header_row, ui.style(ui.row(action_parts), { align = "center", spacing = "small" }))
			end
			table.insert(
				items,
				ui.style(ui.row(header_row), { justify = "between", align = "center", spacing = "small" })
			)
		end
	end

	local alert = chrome.alert
	if alert ~= nil then
		table.insert(
			items,
			ui.style(
				ui.stack({
					ui.style(
						ui.row({
							kit.body(alert.title, "bad"),
							ui.button("Dismiss", { kind = "run_header_dismiss_alert" }, "run-alert-dismiss-btn"),
						}),
						{ spacing = "normal" }
					),
					kit.caption(alert.message),
				}),
				{ spacing = "small" }
			)
		)
	end

	local agents: agent_panel.Page? = state.agents
	if agents and agents.page == "panel" then
		table.insert(items, agent_panel.render_banner(agents.panel, window, navigation))
	end

	local direnv: heiko.DirenvContributions? = state.direnv_contributions
	if direnv then
		local direnv_banner = direnv_contributions.render_banner(direnv, navigation)
		if direnv_banner ~= nil then
			table.insert(items, direnv_banner)
		end
	end

	local mcp: mcp_contributions.View? = state.mcp_contributions
	if mcp then
		local mcp_status = mcp_contributions.render_status(mcp, navigation)
		if mcp_status ~= nil then
			table.insert(items, mcp_status)
		end
	end

	local plugin_banners = children["native/run-banners"]
	local show_plugin_banners = plugin_banners ~= nil
		and (not phone_chrome or phone_nav.has_run_banners == true)

	if #items == 0 then
		if show_plugin_banners then
			return ui.with_header(plugin_banners, body)
		end
		return body
	end

	local header: heiko.Piece = {
		piece = "stack",
		key = "run-header",
		children = items,
	}
	if show_plugin_banners then
		header = ui.style(ui.stack({ header, plugin_banners }), { spacing = "none" })
	end
	return ui.with_header(header, body)
end

return table.freeze({ render = render })
