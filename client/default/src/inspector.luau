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
local ROW_HEIGHT = 42
local CONTEXT_WINDOW_TOKENS = 272000
local METER_TICKS = 24

local function status_mark(status: string): string?
	local lower = string.lower(status)
	if lower == "working" or lower == "running" then
		return "working"
	elseif lower == "waiting" or lower == "asks" or lower == "ask" then
		return "waiting"
	elseif lower == "done" or lower == "met" or lower == "finished" then
		return "done"
	elseif lower == "failed" or lower == "error" then
		return "failed"
	elseif lower == "stopped" or lower == "idle" then
		return "stopped"
	elseif lower == "held" or lower == "paused" then
		return "held"
	elseif lower == "ready to land" or lower == "landed" or lower == "ready" then
		return "ready_to_land"
	end
	return nil
end

local function parse_tokens(raw: string): number
	local trimmed = string.match(raw, "^%s*(.-)%s*$") or ""
	local num_m = string.match(trimmed, "^([%d%.]+)[Mm]$")
	if num_m ~= nil then
		return (tonumber(num_m) or 0) * 1000000
	end
	local num_k = string.match(trimmed, "^([%d%.]+)[Kk]$")
	if num_k ~= nil then
		return (tonumber(num_k) or 0) * 1000
	end
	return tonumber(trimmed) or 0
end

local function context_meter(tokens: string): string
	local count = parse_tokens(tokens)
	if count <= 0 then
		return "0/" .. tostring(METER_TICKS)
	end
	local filled = math.floor((count / CONTEXT_WINDOW_TOKENS) * METER_TICKS + 0.5)
	if filled < 1 then
		filled = 1
	elseif filled > METER_TICKS then
		filled = METER_TICKS
	end
	return tostring(filled) .. "/" .. tostring(METER_TICKS)
end

local function meta_row(label: string, value: string, value_style: heiko.Style?): heiko.Piece
	local style: heiko.Style = value_style or { text = "body" }
	return ui.style(
		ui.row({
			ui.style(ui.text(label), { text = "caption" }),
			ui.style(ui.text(value), style),
		}),
		{ justify = "between", align = "center", spacing = "small" }
	)
end

local function detail_rows(
	insp: heiko.Inspector,
	window: heiko.Window,
	nav: heiko.Navigation
): { heiko.VirtualRow }
	local rows: { heiko.VirtualRow } = {}
	local details = insp.details
	if details ~= nil then
		local mark = status_mark(details.status)
		local status_style: heiko.Style = if mark ~= nil
			then { text = "body", mark = mark }
			else { text = "body" }
		table.insert(rows, { id = "status", content = meta_row("Status", details.status, status_style) })
		table.insert(rows, { id = "turn", content = meta_row("Turn", tostring(details.turns)) })
		table.insert(rows, { id = "model", content = meta_row("Model", details.model, { text = "mono" }) })
		table.insert(rows, { id = "mode", content = meta_row("Mode", details.mode, { text = "mono" }) })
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
			table.insert(rows, {
				id = "repos-heading",
				content = ui.style(ui.text("Repositories"), { text = "caption" }),
			})
			for idx, repo in details.repositories do
				table.insert(rows, {
					id = "repo-" .. tostring(idx),
					content = ui.style(ui.text(repo), { text = "body", icon = "repo" }),
				})
			end
		end
		if window.run_chrome ~= nil and window.run_chrome.available and window.run_chrome.branch ~= "" then
			table.insert(rows, {
				id = "branch",
				content = meta_row("Branch", window.run_chrome.branch, { text = "mono" }),
			})
		end
		table.insert(rows, {
			id = "context-heading",
			content = ui.style(ui.text("Context"), { text = "caption" }),
		})
		table.insert(rows, {
			id = "context",
			content = ui.style(ui.text(details.tokens .. " tokens"), {
				text = "body",
				meter = context_meter(details.tokens),
			}),
		})
		if details.limits ~= nil and #details.limits > 0 then
			table.insert(rows, {
				id = "limits-heading",
				content = ui.style(ui.text("Limits"), { text = "caption" }),
			})
			for idx, limit in details.limits do
				table.insert(rows, {
					id = "limit-" .. tostring(idx),
					content = ui.style(ui.text(limit.label .. "  " .. limit.value), {
						text = "caption",
						meter = limit.meter,
					}),
				})
			end
		end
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

	local header_row = ui.style(ui.row(header_controls), { justify = "between", align = "center", spacing = "small" })
	local header: heiko.Piece
	if #insp.tabs > 0 then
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

		header = ui.style(
			ui.stack({
				header_row,
				ui.style(ui.row(tab_buttons), { spacing = "small" }),
			}),
			{ spacing = "small" }
		)
	else
		header = header_row
	end

	local body: heiko.Piece
	if insp.selected == "details" then
		local rows = detail_rows(insp, window, nav)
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
