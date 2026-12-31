--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local agent_panel = require("./agent-panel")
local DRAWER = kit.INSPECTOR_DRAWER
local CONTEXT_WINDOW_TOKENS = 272000
local METER_TICKS = 24
local LABEL_COL_WIDTH = 88

type Limit = { label: string, value: string, meter: string }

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

local function parse_meter(meter: unknown): (number?, number?)
	if type(meter) ~= "string" then
		return nil, nil
	end
	local filled_str, total_str = string.match(meter, "^(%d+)/(%d+)$")
	local filled = if filled_str ~= nil then tonumber(filled_str) else nil
	local total = if total_str ~= nil then tonumber(total_str) else nil
	if filled == nil or total == nil or total <= 0 then
		return nil, nil
	end
	return filled, total
end

local function meta_row(label: string, value: heiko.Piece): heiko.Piece
	local label_col = ui.style(
		ui.row({ kit.caption(label) }),
		{ max_width = LABEL_COL_WIDTH, align = "center" }
	)
	local value_col = ui.style(
		ui.row({ value }),
		{ grow = true, align = "center" }
	)
	return ui.style(
		ui.row({ label_col, value_col }),
		{ align = "center", spacing = "small" }
	)
end

local function detail_body(
	insp: any,
	window: any,
	nav: heiko.Navigation
): heiko.Piece
	local sections: { heiko.Piece } = {}
	local details = insp.details
	local chrome = window.state.run_chrome

	if details ~= nil then
		local has_checkout = type(details.checkout) == "string" and #details.checkout > 0
		local status_style: heiko.Style = { text = "body", mark = details.status }
		local meta_items: { heiko.Piece } = {
			meta_row("Status", ui.style(ui.text(kit.run_label(details.status)), status_style)),
			meta_row("Turn", kit.body(tostring(details.turns))),
			meta_row("Model", ui.badge(details.model)),
			meta_row("Reasoning", ui.badge(details.mode or "—")),
		}
		if type(details.agent) == "string" and #details.agent > 0 and (has_checkout or details.agent ~= "coder") then
			table.insert(meta_items, meta_row("Agent", kit.body(details.agent)))
		end
		if type(details.started) == "string" and #details.started > 0 then
			table.insert(
				meta_items,
				meta_row("Started", kit.body(details.started))
			)
		end
		if type(details.error) == "string" and #details.error > 0 then
			table.insert(
				meta_items,
				kit.caption("Error · " .. details.error, "bad")
			)
		end
		table.insert(sections, kit.stack(meta_items, "normal"))

		local repo_items: { heiko.Piece } = {}
		if has_checkout then
			table.insert(repo_items, meta_row("Checkout", kit.body(details.checkout)))
		end
		if
			has_checkout
			and chrome ~= nil
			and chrome.kind == "ready"
			and type(chrome.branch) == "string"
			and #chrome.branch > 0
			and chrome.branch ~= "main"
			and chrome.branch ~= "master"
		then
			table.insert(repo_items, meta_row("Branch", ui.badge(chrome.branch)))
		end
		if #repo_items > 0 then
			table.insert(sections, kit.stack(repo_items, "small"))
		end

		local token_count = parse_tokens(details.tokens)
		local context_piece = if token_count > 0
			then kit.bars(details.tokens .. " tokens", math.max(1 / METER_TICKS, token_count / CONTEXT_WINDOW_TOKENS), {
				ticks = METER_TICKS,
				text = "body",
			})
			else kit.body(details.tokens .. " tokens")
		table.insert(
			sections,
			kit.stack({
				kit.caption("Context"),
				context_piece,
			}, "small")
		)

		local limits: { Limit }? = details.limits
		if limits ~= nil and #limits > 0 then
			local limit_items: { heiko.Piece } = {
				kit.caption("Limits"),
			}
			for _, limit in limits do
				local filled, total = parse_meter(limit.meter)
				if filled ~= nil and total ~= nil then
					table.insert(
						limit_items,
						kit.bars(limit.label, filled / total, {
							ticks = total,
							value = limit.value,
						})
					)
				else
					table.insert(limit_items, kit.caption(limit.label .. "  " .. limit.value))
				end
			end
			table.insert(sections, kit.stack(limit_items, "small"))
		end
	end

	local content = kit.stack(sections, "large")

	local events_chevron = if insp.events_open then "down" else "chevron"
	local events_row = ui.style(
		ui.row({
			ui.style(
				ui.button(
					"Events",
					{ kind = "inspector_toggle_events" },
					"inspector-events-toggle"
				),
				{
					selected = insp.events_open,
					variant = "ghost",
					grow = true,
					accessible_name = string.format("Events (%d)", insp.event_count),
				}
			),
			kit.caption(tostring(insp.event_count)),
			ui.style(ui.text(""), { text = "caption", icon = events_chevron }),
		}),
		{ align = "center", spacing = "small" }
	)

	local footer_items: { heiko.Piece } = {
		events_row,
	}
	if insp.events_open then
		if #insp.events == 0 then
			table.insert(footer_items, kit.caption("No events yet."))
		else
			for _, ev in insp.events do
				table.insert(footer_items, kit.caption(ev.text))
			end
		end
	end

	return ui.with_footer(content, kit.stack(footer_items, "small"))
end

local function render_panel(
	insp: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	if not insp.open then
		return kit.caption("Details")
	end

	local close_action: any = if insp.placement == "drawer"
		then { kind = "dismiss_overlay", id = DRAWER }
		else { kind = "inspector_toggle" }
	local close_key = if insp.placement == "drawer" then "inspector-close-btn" else "inspector-toggle"
	local close_btn = ui.style(
		ui.button("Close", close_action, close_key),
		{ variant = "ghost", accessible_name = "Close details" }
	)

	local leading: heiko.Piece
	if #insp.tabs > 0 then
		local tab_items: { kit.TabItem } = {
			{ id = "details", label = "Details", key = "inspector-tab-details" },
		}
		for _, tab in insp.tabs do
			table.insert(tab_items, { id = tab.id, label = tab.title, key = "inspector-tab-" .. tab.id })
		end
		leading = kit.tabs(tab_items, insp.selected, function(id: string)
			return kit.dispatch({ kind = "inspector_select", section = id })
		end)
	else
		leading = kit.heading("Details")
	end
	local header = kit.between({ leading, close_btn }, "small", "center")

	local body: heiko.Piece
	if insp.selected == "details" then
		body = detail_body(insp, window, nav)
		local state = window.state
		local agents: agent_panel.Page? = state.agents
		if agents and agents.page == "panel" then
			local panel = agent_panel.render_inspector(agents.panel, window, nav, children, {
				notices = if agents.notices then require("./agents-notices").render(agents.notices, window, nav, children) else nil,
				wakes = require("./agent-wakes").render(agents.wakes, window, nav),
				keys = if state.agent_keys and state.agent_keys.placement == "inspector_preview"
					then require("./agent-keys").render(state.agent_keys, window, nav, children) else nil,
			})
			body = ui.with_header(panel, body)
		end
		local artifacts = state.tool_artifacts
		if artifacts and (#artifacts.artifacts > 0 or artifacts.grant_error ~= nil) and kit.enabled(window, "heiko-tools") then
			body = ui.with_header(require("./tool-artifacts").render_inspector(artifacts, nav, children), body)
		end
	else
		body = children["native/inspector-panel"] or kit.caption("Panel unavailable.")
	end

	if header ~= nil then
		return ui.with_header(header, body)
	end
	return body
end

local function render_drawer(
	insp: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	anchor: string
): heiko.Overlay
	return ui.overlay({
		id = DRAWER,
		anchor = anchor,
		alternate_anchor = agent_panel.drawer_anchor(window),
		label = "Run details",
		kind = "drawer",
		content = render_panel(insp, window, nav, children),
	})
end

local function render_toggle(insp: any): heiko.Piece
	local action: any = if insp.placement == "drawer"
		then { kind = "open_overlay", id = DRAWER }
		else { kind = "inspector_toggle" }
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
