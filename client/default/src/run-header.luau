local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local tabs = require("./tabs")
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
	local mcp: mcp_contributions.View? = state.mcp_contributions
	local mcp_status = if mcp
		then mcp_contributions.render_status(mcp, not phone_chrome and tabs.narrow(window))
		else nil
	local agents: agent_panel.Page? = state.agents
	local agent_parts = if agents and agents.page == "panel" then agent_panel.header_parts(agents.panel, window) else {}
	local own_line = compact or tabs.narrow(window)
	if phone_chrome then
		if mcp_status then table.insert(items, mcp_status) end
	else
		-- The tab says which run this is.
		local title_parts = { kit.heading(chrome.owner) }
		if not state.tabs then table.insert(title_parts, kit.caption(chrome.title)) end
		local title_block = kit.action_row(title_parts)

		local action_parts: { heiko.Piece } = {}
		if mcp_status ~= nil then
			table.insert(action_parts, mcp_status)
		end
		if details_toggle ~= nil then
			table.insert(action_parts, details_toggle)
		end
		if not own_line then
			for _, part in agent_parts do
				table.insert(action_parts, part)
			end
		end
		if chrome.control.kind == "cancelling" then
			table.insert(action_parts, kit.caption("Cancelling…"))
		elseif chrome.control.kind == "live" then
			table.insert(
				action_parts,
				kit.button(
					"Stop",
					kit.dispatch({ kind = "run_header_cancel", run = chrome.run }),
					"run-stop-btn",
					"ghost"
				)
			)
		end

		local sizes = tabs.sizes(window)
		if sizes then table.insert(action_parts, sizes) end

		if compact then
			table.insert(items, title_block)
			if #action_parts > 0 then
				table.insert(items, kit.action_row(action_parts))
			end
		else
			local header_row: { heiko.Piece } = { title_block }
			if #action_parts > 0 then
				table.insert(header_row, kit.action_row(action_parts))
			end
			table.insert(items, kit.between(header_row, "small", "center"))
		end
	end

	if own_line and #agent_parts > 0 then
		table.insert(items, kit.action_row(agent_parts))
	end

	local alert = chrome.alert
	if alert ~= nil then
		table.insert(
			items,
			kit.stack({
				kit.row({
					kit.body(alert.title, "bad"),
					kit.button("Dismiss", kit.dispatch({ kind = "run_header_dismiss_alert" }), "run-alert-dismiss-btn"),
				}, "normal"),
				kit.caption(alert.message),
			}, "small")
		)
	end

	local direnv: heiko.DirenvContributions? = state.direnv_contributions
	if direnv then
		local direnv_banner = direnv_contributions.render_banner(direnv, navigation)
		if direnv_banner ~= nil then
			table.insert(items, direnv_banner)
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
