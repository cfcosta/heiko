--!strict

local heiko = require("heiko")
local ui = heiko.ui
local agent_panel = require("agent-panel")
local agents_notices = require("agents-notices")
local agent_wakes = require("agent-wakes")
local agent_keys = require("agent-keys")
local tool_artifacts = require("tool-artifacts")
local codemode_decisions = require("codemode-decisions")

local DRAWER = "inspector-drawer"
local DETAILS_LIST_KEY = "inspector-details"
local ROW_HEIGHT = 32

local function meta_row(label: string, value: string): heiko.Piece
	return ui.style(
		ui.row({
			ui.style(ui.text(label), { text = "caption" }),
			ui.style(ui.text(value), { text = "body" }),
		}),
		{ justify = "between", spacing = "small" }
	)
end

local function detail_rows(insp: heiko.Inspector, nav: heiko.Navigation): { heiko.VirtualRow }
	local rows: { heiko.VirtualRow } = {}
	local details = insp.details
	if details ~= nil then
		table.insert(rows, { id = "status", content = meta_row("Status", details.status) })
		table.insert(rows, { id = "turn", content = meta_row("Turn", tostring(details.turns)) })
		table.insert(rows, { id = "model", content = meta_row("Model", details.model) })
		table.insert(rows, { id = "mode", content = meta_row("Mode", details.mode) })
		table.insert(rows, { id = "agent", content = meta_row("Agent", details.agent) })
		if details.error ~= nil then
			table.insert(rows, {
				id = "error",
				content = ui.style(ui.text("Error · " .. details.error), { text = "caption", tone = "bad" }),
			})
		end
		if #details.repositories == 0 then
			table.insert(rows, {
				id = "repos-empty",
				content = meta_row("Repositories", "None"),
			})
		else
			for idx, repo in details.repositories do
				table.insert(rows, {
					id = "repo-" .. tostring(idx),
					content = meta_row("Repo", repo),
				})
			end
		end
		table.insert(rows, { id = "context", content = meta_row("Context", details.tokens .. " tokens") })
	end

	table.insert(rows, {
		id = "events-toggle",
		content = ui.style(
			ui.button(
				string.format("Events (%d)", insp.event_count),
				nav.inspector({ kind = "toggle_events" }),
				"inspector-events-toggle"
			),
			{ selected = insp.events_open, variant = "ghost" }
		),
	})

	if insp.events_open then
		if #insp.events == 0 then
			table.insert(rows, {
				id = "events-empty",
				content = ui.style(ui.text("No events yet."), { text = "caption" }),
			})
		else
			for _, ev in insp.events do
				table.insert(rows, {
					id = ev.id,
					content = ui.style(ui.text(ev.text), { text = "caption" }),
				})
			end
		end
	end

	return rows
end

local function render_panel(
	insp: heiko.Inspector,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	if not insp.open then
		return ui.style(ui.text("Details"), { text = "caption" })
	end

	local header_controls: { heiko.Piece } = {
		ui.style(ui.text("Details"), { text = "heading" }),
	}
	if insp.placement == "drawer" then
		table.insert(
			header_controls,
			ui.style(
				ui.button("Close", nav.dismiss_overlay(DRAWER), "inspector-close-btn"),
				{ variant = "ghost" }
			)
		)
	else
		table.insert(
			header_controls,
			ui.style(
				ui.button("Hide", nav.inspector({ kind = "toggle" }), "inspector-hide-btn"),
				{ variant = "ghost" }
			)
		)
	end

	local tab_buttons: { heiko.Piece } = {
		ui.style(
			ui.button(
				"Details",
				nav.inspector({ kind = "select", section = "details" }),
				"inspector-tab-details"
			),
			{ selected = insp.selected == "details", accessible_name = "Details", variant = "tab" }
		),
	}
	for _, tab in insp.tabs do
		table.insert(
			tab_buttons,
			ui.style(
				ui.button(
					tab.title,
					nav.inspector({ kind = "select", section = tab.id }),
					"inspector-tab-" .. tab.id
				),
				{ selected = insp.selected == tab.id, accessible_name = tab.title, variant = "tab" }
			)
		)
	end

	local header = ui.style(
		ui.stack({
			ui.style(ui.row(header_controls), { justify = "between", spacing = "small" }),
			ui.style(ui.row(tab_buttons), { spacing = "small" }),
		}),
		{ spacing = "small" }
	)

	local body: heiko.Piece
	if insp.selected == "details" then
		local rows = detail_rows(insp, nav)
		local source: heiko.VirtualSource = {
			key = DETAILS_LIST_KEY,
			count = #rows,
			revision = insp.revision,
			row_height = ROW_HEIGHT,
			locate = function(_)
				return nil
			end,
			read_rows = function(start, length)
				local slice: { heiko.VirtualRow } = {}
				for index = start, start + length - 1 do
					local entry = rows[index + 1]
					if entry ~= nil then
						table.insert(slice, entry)
					end
				end
				return { revision = insp.revision, rows = slice }
			end,
		}
		body = ui.virtual_list(source, window.virtual_lists[DETAILS_LIST_KEY])
		if window.agent_panel ~= nil then
			local notices_piece = if window.agents_notices ~= nil and #window.agents_notices.notices > 0
				then agents_notices.render(window.agents_notices, window, nav, children)
				else nil
			local wakes_piece = if window.agent_wakes ~= nil and window.agent_wakes.placement == "inspector_preview"
				then agent_wakes.render(window.agent_wakes, window, nav)
				else nil
			local keys_piece = if window.agent_keys ~= nil and window.agent_keys.placement == "inspector_preview"
				then agent_keys.render(window.agent_keys, window, nav, children)
				else nil
			body = ui.with_header(
				agent_panel.render_inspector(window.agent_panel, window, nav, children, {
					notices = notices_piece,
					wakes = wakes_piece,
					keys = keys_piece,
				}),
				body
			)
		end
		if
			window.tool_artifacts ~= nil
			and (#window.tool_artifacts.artifacts > 0 or window.tool_artifacts.grant_error ~= nil)
		then
			body = ui.with_header(
				tool_artifacts.render_inspector(window.tool_artifacts, nav, children),
				body
			)
		end
		if
			window.codemode_decisions ~= nil
			and (
				window.codemode_decisions.store_count > 0
				or #window.codemode_decisions.modules > 0
				or #window.codemode_decisions.promotions > 0
				or window.codemode_decisions.has_review_slot
				or window.codemode_decisions.last_error ~= nil
			)
		then
			local cm_piece = codemode_decisions.render_inspector(window.codemode_decisions, nav, children)
			if cm_piece ~= nil then
				body = ui.with_header(cm_piece, body)
			end
		end
	elseif insp.has_panel_body then
		body = children["native/inspector-panel"]
			or ui.style(ui.text("Panel unavailable."), { text = "caption" })
	else
		body = ui.style(ui.text("Panel unavailable."), { text = "caption" })
	end

	return ui.with_header(header, body)
end

local function render_drawer(
	insp: heiko.Inspector,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	anchor: string
): heiko.Overlay
	return ui.overlay({
		id = DRAWER,
		anchor = anchor,
		label = "Run details",
		kind = "drawer",
		content = render_panel(insp, window, nav, children),
	})
end

local function render_toggle(insp: heiko.Inspector, nav: heiko.Navigation): heiko.Piece
	local action = if insp.placement == "drawer"
		then nav.open_overlay(DRAWER)
		else nav.inspector({ kind = "toggle" })
	return ui.style(ui.button("Details", action, "inspector-toggle"), {
		selected = insp.open,
		accessible_name = "Details",
		variant = "ghost",
	})
end

return table.freeze({
	DRAWER = DRAWER,
	render_panel = render_panel,
	render_drawer = render_drawer,
	render_toggle = render_toggle,
})
