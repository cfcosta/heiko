--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local agent_panel = require("./agent-panel")
local layout = {}

-- The session beside what it changed.
local SESSION = 420

-- A plugin can disappear while its page is still open.
local function main(window: heiko.Window, navigation: heiko.Navigation, children: heiko.RootChildren, overlays: { heiko.Overlay }): heiko.Piece
	local state = window.state
	local agents: agent_panel.Page? = state.agents
	local function unavailable(): heiko.Piece
		return heiko.ui.text("This page is unavailable.")
	end
	if state.route ~= nil and state.route.route == "home" then
		if state.agent_team then
			return require("./agent-home").render(
				state.agent_team,
				require("./agent-team").apps(window, children, "inline"),
				window
			)
		end
		return unavailable()
	elseif state.repository_rows then
		return require("./repository-rows").render(state.repository_rows, window, navigation, children)
	elseif state.models_page then
		return require("./models-page").render(state.models_page, window, navigation, children)
	elseif state.model_accounts then
		return require("./models-page").render_accounts(state.model_accounts, window, navigation, children)
	elseif state.plugin_directory then
		return require("./plugin-directory").render(state.plugin_directory, window.virtual_lists["plugin-directory"], children["native/client-releases"], window.viewport.width >= 720)
	elseif state.more then
		return require("./more").render(window, navigation)
	elseif state.issues_board then
		if not kit.enabled(window, "heiko-issues") then return unavailable() end
		return require("./issues-board").render(state.issues_board, window, navigation, children)
	elseif state.route ~= nil and state.route.route == "pull_request" then
		return require("./run-change").render(window, children)
	elseif state.active_work then
		return require("./active-work").render(state.active_work, window, navigation)
	elseif state.conversations then
		return require("./conversations").render(state.conversations, window, navigation)
	elseif state.issue_detail then
		if not kit.enabled(window, "heiko-issues") then return unavailable() end
		return require("./issue-detail").render(state.issue_detail, window, navigation, children)
	elseif state.phones_management then
		if not kit.enabled(window, "heiko-phones") then return unavailable() end
		return require("./phones-management").render(state.phones_management, window, navigation, children)
	elseif state.decide_settings and state.decide_settings.placement == "key_page" then
		if not kit.enabled(window, "heiko-decide") then return unavailable() end
		return require("./decide-settings").render(state.decide_settings, navigation, children)
	elseif state.outputs_read then
		if not kit.enabled(window, "heiko-outputs") then return unavailable() end
		local read = require("./outputs-read").render(state.outputs_read, window, navigation)
		if state.outputs_destination then
			local destination = require("./outputs-destination").render(state.outputs_destination, window, navigation, children)
			return heiko.ui.with_footer(read, destination)
		end
		return read
	elseif state.outputs_destination then
		if not kit.enabled(window, "heiko-outputs") then return unavailable() end
		return require("./outputs-destination").render(state.outputs_destination, window, navigation, children)
	elseif state.mcp_editor then
		if not kit.enabled(window, "heiko-mcp") then return unavailable() end
		return require("./mcp-editor").render(state.mcp_editor, window, navigation, children)
	elseif state.direnv_settings then
		if not kit.enabled(window, "heiko-direnv") then return unavailable() end
		return require("./direnv-settings").render(state.direnv_settings, window, navigation, children)
	elseif agents and agents.page == "wakes" then
		if not kit.enabled(window, "heiko-agents") then return unavailable() end
		return require("./agent-wakes").render(agents.wakes, window, navigation)
	elseif state.agent_keys and state.agent_keys.placement == "full_page" then
		if not kit.enabled(window, "heiko-agents") then return unavailable() end
		return require("./agent-keys").render(state.agent_keys, window, navigation, children)
	elseif agents and agents.page == "overview" then
		if not kit.enabled(window, "heiko-agents") then return unavailable() end
		local notice_ui = require("./agents-notices")
		local rows = agents.notices
		local notices = if rows then notice_ui.render(rows, window, navigation, children) else nil
		return require("./agents-overview").render(agents.overview, window, navigation, children, notices)
	elseif state.agent_app then
		if not kit.enabled(window, "heiko-agents") then return unavailable() end
		return require("./agent-app").render(state.agent_app, window, navigation, children, overlays)
	elseif state.agent_settings then
		if not kit.enabled(window, "heiko-agents") then return unavailable() end
		return require("./agent-settings").render(state.agent_settings, window, navigation, children)
	elseif state.plugin_details then
		return require("./plugin-details").render(state.plugin_details, window, navigation, children)
	elseif state.settings then
		return require("./settings").render(state.settings, children)
	elseif state.new_run then
		return require("./new-run").render(state.new_run, window, navigation, children)
	elseif state.run_chrome then
		local shown = require("./tabs").size(window)
		if shown == "thing" then
			return require("./run-change").render(window, children)
		end
		local transcript = require("./transcript-page")
		local page: transcript.Page? = state.transcript_page
		local run_body = if page and state.run_chrome.kind == "ready"
			then transcript.render(page, window, navigation, children)
			else heiko.ui.text("This run is unavailable.")
		if state.run_chrome.kind == "ready" then
			local steer_ui = require("./run-steer").render(state.run_chrome)
			if steer_ui ~= nil then
				run_body = heiko.ui.with_footer(run_body, steer_ui)
			end
		end
		local insp = state.inspector
		local details_toggle = if insp
				and state.phone_navigation == nil
				and not (insp.placement == "pane" and insp.open)
			then require("./inspector").render_toggle(insp)
			else nil
		local run_view = require("./run-header").render(state.run_chrome, window, navigation, run_body, children, details_toggle)
		if shown == "both" then
			return heiko.ui.split(run_view, require("./run-change").render(window, children), SESSION, "right")
		end
		if insp and insp.placement == "pane" and insp.open then
			return heiko.ui.split(require("./inspector").render_panel(insp, window, navigation, children), run_view, 280, "right")
		end
		return run_view
	end
	return unavailable()
end

function layout.render(window: heiko.Window, navigation: heiko.Navigation, _body: heiko.Piece, children: heiko.RootChildren): heiko.Piece | heiko.WindowLayout
	local state = window.state
	if state.pair_flow then
		return require("./pair-flow").render(state.pair_flow, navigation, children)
	end
	if state.setup then
		return require("./setup").render(window, state.setup, navigation, children)
	end
	local overlays: { heiko.Overlay } = {}
	local content = main(window, navigation, children, overlays)
	local banners: { heiko.Piece } = {}
	local agents: agent_panel.Page? = state.agents
	if agents and agents.page == "notices" and kit.enabled(window, "heiko-agents") then
		local notice_banner = require("./agents-notices").render(agents.notices, window, navigation, children)
		if notice_banner ~= nil then
			table.insert(banners, notice_banner)
		end
	end
	if state.direnv_contributions and kit.enabled(window, "heiko-direnv") then
		local env_banner = require("./direnv-contributions").render_inbox(
			state.direnv_contributions,
			navigation,
			children
		)
		if env_banner ~= nil then
			table.insert(banners, env_banner)
		end
	end
	if #banners > 0 then
		local banner = if #banners == 1 then banners[1] else kit.stack(banners, "small")
		content = heiko.ui.with_header(banner, content)
	end
	if state.agent_team then
		content = require("./agent-team").wrap(state.agent_team, content, window, children, overlays)
	end
	if state.tabs then
		content = heiko.ui.with_header(require("./tabs").render(state.tabs), content)
	end
	local insp = state.inspector
	local inspector_drawer_id: string? = nil
	if insp and insp.placement == "drawer" then
		local inspector = require("./inspector")
		local anchor = if state.phone_navigation then "phone-details" else "inspector-toggle"
		table.insert(overlays, inspector.render_drawer(insp, window, navigation, children, anchor))
		if state.phone_navigation then
			inspector_drawer_id = inspector.DRAWER
		end
	end
	local sidebar_data = state.sidebar
	local phone_nav_data = state.phone_navigation
	local phone_drawer_data = state.phone_drawer
	if sidebar_data then
		content = heiko.ui.split(
			require("./sidebar").render(sidebar_data, window.virtual_lists["desktop-sidebar"], navigation, children, window),
			content
		)
	elseif phone_nav_data and phone_drawer_data then
		local drawer: heiko.Overlay
		content, drawer = require("./phone-navigation").render(window, navigation, content, inspector_drawer_id)
		table.insert(overlays, drawer)
	end
	local palette = require("./search-palette")
	local query: palette.Search? = state.search
	local search = if query then palette.render(query, navigation, phone_nav_data ~= nil or window.viewport.width < 720) else nil
	if #overlays > 0 or search then
		return heiko.ui.window(content, overlays, search)
	end
	return content
end

return table.freeze(layout)
