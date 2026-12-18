local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local run_fork = require("./run-fork")
local direnv_contributions = require("./direnv-contributions")
local agent_panel = require("./agent-panel")
local mcp_contributions = require("./mcp-contributions")

local function render(
	chrome_arg: any,
	window: any,
	navigation: heiko.Navigation,
	body: heiko.Piece,
	children: heiko.RootChildren,
	details_toggle: heiko.Piece?
): heiko.Piece
	local chrome = if window and window.state and window.state.run_chrome ~= nil
		then window.state.run_chrome
		else chrome_arg
	if not chrome.available then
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
	local state: any = (window :: any).state
	local phone_nav = if state ~= nil then state.phone_navigation else nil
	local phone_chrome = compact and phone_nav ~= nil
	local items: { heiko.Piece } = {}
	if not phone_chrome then
		local breadcrumb = if type(chrome.project) == "string" and #chrome.project > 0
			then chrome.project
			else chrome.branch
		local title_parts: { heiko.Piece } = {}
		if type(breadcrumb) == "string" and #breadcrumb > 0 then
			table.insert(title_parts, kit.caption(breadcrumb))
			table.insert(title_parts, kit.caption("/"))
		end
		table.insert(title_parts, kit.body(chrome.title))
		local title_block = ui.style(ui.row(title_parts), { align = "center", spacing = "small" })

		local action_parts: { heiko.Piece } = {}
		if details_toggle ~= nil then
			table.insert(action_parts, details_toggle)
		end
		local review = chrome.review
		if review ~= nil then
			local push_style: heiko.Style = { variant = "primary" }
			if review.unpushed ~= nil and review.unpushed > 0 then
				push_style.badge = tostring(review.unpushed)
			elseif type(review.stage) == "string" and #review.stage > 0 then
				push_style.badge = review.stage
			end
			table.insert(
				action_parts,
				ui.style(
					ui.button("Push", { kind = "run_header_open_review" }, "run-review-ship"),
					push_style
				)
			)
		end
		table.insert(
			action_parts,
			ui.style(
				ui.button("Fork", { kind = "run_header_fork" }, "btn-fork"),
				{ variant = "ghost" }
			)
		)
		if chrome.can_cancel then
			if chrome.cancelling then
				table.insert(
					action_parts,
					kit.caption("Cancelling…")
				)
			else
				table.insert(
					action_parts,
					ui.style(
						ui.button("Cancel the run", { kind = "run_header_cancel" }, "run-stop-btn"),
						{ variant = "ghost" }
					)
				)
			end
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

	if chrome.fork_origin ~= nil then
		table.insert(
			items,
			kit.caption("Forked from turn " .. tostring(chrome.fork_origin))
		)
	end

	for _, slot in window.slots do
		if slot.point == "run_status" then
			local child = children[slot.name]
			if child then
				table.insert(items, child)
			end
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

	if state ~= nil and state.agent_panel ~= nil then
		table.insert(items, agent_panel.render_banner(state.agent_panel, window, navigation))
	end

	if state ~= nil and state.direnv_contributions ~= nil then
		local direnv_banner = direnv_contributions.render_banner(state.direnv_contributions, navigation)
		if direnv_banner ~= nil then
			table.insert(items, direnv_banner)
		end
	end

	if state ~= nil and state.mcp_contributions ~= nil then
		local mcp_status = mcp_contributions.render_status(state.mcp_contributions, navigation)
		if mcp_status ~= nil then
			table.insert(items, mcp_status)
		end
	end

	local plugin_banners = children["native/run-banners"]
	local show_plugin_banners = plugin_banners ~= nil
		and (not phone_chrome or phone_nav.has_run_banners == true)

	local fork_state = if window and window.state and window.state.run_fork ~= nil
		then window.state.run_fork
		else window.run_fork
	local fork_failure = chrome.fork_failure
	if fork_state ~= nil then
		if fork_state.failure ~= nil then
			table.insert(items, run_fork.render_failure(fork_state.failure, navigation))
		end
	elseif fork_failure ~= nil then
		local detail: { heiko.Piece } = {
			kit.body("Could not fork the run", "bad"),
			kit.caption(fork_failure.error),
		}
		if type(fork_failure.prompt) == "string" and #fork_failure.prompt > 0 then
			table.insert(detail, kit.caption(fork_failure.prompt))
		end
		local controls: { heiko.Piece } = {
			ui.button("Retry", { kind = "run_header_retry_fork" }, "fork-retry-btn"),
		}
		if fork_failure.can_edit then
			table.insert(controls, ui.button("Edit draft", { kind = "run_header_edit_fork" }, "fork-edit-btn"))
		end
		table.insert(controls, ui.button("Dismiss", { kind = "run_header_dismiss_fork" }, "fork-dismiss-btn"))
		table.insert(detail, kit.row(controls, "small"))
		table.insert(items, kit.stack(detail, "small"))
	end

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
