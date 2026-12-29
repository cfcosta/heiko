--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local agent_panel = require("./agent-panel")
local DRAWER = kit.INSPECTOR_DRAWER
local CONTEXT_WINDOW_TOKENS = 272000
local METER_TICKS = 24
local LABEL_COL_WIDTH = 88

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
		local status_style: heiko.Style = { text = "body", mark = details.status }
		local meta_items: { heiko.Piece } = {
			meta_row("Status", ui.style(ui.text(kit.run_label(details.status)), status_style)),
			meta_row("Turn", kit.body(tostring(details.turns))),
			meta_row("Model", ui.badge(details.model)),
			meta_row("Reasoning", ui.badge(details.mode or "—")),
			meta_row("Agent", kit.body(details.agent)),
		}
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

		local repo_items: { heiko.Piece } = {
			meta_row("Checkout", if details.checkout then kit.body(details.checkout) else kit.caption("Private directory")),
		}
		if
			chrome ~= nil
			and chrome.kind == "ready"
			and type(chrome.branch) == "string"
			and #chrome.branch > 0
			and chrome.branch ~= "main"
			and chrome.branch ~= "master"
		then
			table.insert(repo_items, meta_row("Branch", ui.badge(chrome.branch)))
		end
		table.insert(sections, kit.stack(repo_items, "small"))

		local context_style: heiko.Style = { text = "body" }
		if parse_tokens(details.tokens) > 0 then
			context_style.meter = context_meter(details.tokens)
		end
		table.insert(
			sections,
			ui.style(
				ui.stack({
					kit.caption("Context"),
					ui.style(ui.text(details.tokens .. " tokens"), context_style),
				}),
				{ spacing = "small" }
			)
		)

		if details.limits ~= nil and #details.limits > 0 then
			local limit_items: { heiko.Piece } = {
				kit.caption("Limits"),
			}
			for _, limit in details.limits do
				table.insert(
					limit_items,
					ui.style(ui.text(limit.label .. "  " .. limit.value), {
						text = "caption",
						meter = limit.meter,
					})
				)
			end
			table.insert(sections, kit.stack(limit_items, "small"))
		end
	end

	local content = kit.stack(sections, "large")

	local details_action: any = if insp.placement == "drawer"
		then { kind = "dismiss_overlay", id = DRAWER }
		else { kind = "inspector_toggle" }
	local details_row = ui.style(
		ui.row({
			ui.style(
				ui.button("Details", details_action, "inspector-footer-details"),
				{
					variant = "ghost",
					grow = true,
					accessible_name = "Hide details",
				}
			),
			ui.style(ui.text(""), { text = "caption", icon = "chevron" }),
		}),
		{ align = "center", spacing = "small" }
	)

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
		details_row,
		ui.rule(),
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

	local header: heiko.Piece? = nil
	if insp.placement == "drawer" then
		local drawer_row = ui.style(
			ui.row({
				kit.heading("Details"),
				ui.style(
					ui.button("Close", ({ kind = "dismiss_overlay", id = DRAWER } :: any), "inspector-close-btn"),
					{ variant = "ghost" }
				),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		)
		if #insp.tabs > 0 then
			local tab_buttons: { heiko.Piece } = {
				ui.style(
					ui.button(
						"Details",
						{ kind = "inspector_select", section = "details" },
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
							{ kind = "inspector_select", section = tab.id },
							"inspector-tab-" .. tab.id
						),
						{ selected = insp.selected == tab.id, accessible_name = tab.title, variant = "tab" }
					)
				)
			end
			header = ui.style(
				ui.stack({
					drawer_row,
					kit.row(tab_buttons, "small"),
				}),
				{ spacing = "small" }
			)
		else
			header = drawer_row
		end
	elseif #insp.tabs > 0 then
		local tab_buttons: { heiko.Piece } = {
			ui.style(
				ui.button(
					"Details",
					{ kind = "inspector_select", section = "details" },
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
						{ kind = "inspector_select", section = tab.id },
						"inspector-tab-" .. tab.id
					),
					{ selected = insp.selected == tab.id, accessible_name = tab.title, variant = "tab" }
				)
			)
		end
		header = kit.row(tab_buttons, "small")
	end

	local body: heiko.Piece
	if insp.selected == "details" then
		body = detail_body(insp, window, nav)
		local state = window.state
		if state.agent_panel and kit.enabled(window, "heiko-agents") then
			local panel = agent_panel.render_inspector(state.agent_panel, window, nav, children, {
				notices = if state.agents_notices then require("./agents-notices").render(state.agents_notices, window, nav, children) else nil,
				wakes = if state.agent_wakes and state.agent_wakes.placement == "inspector_preview"
					then require("./agent-wakes").render(state.agent_wakes, window, nav) else nil,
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
		body = (if insp.has_panel_body then children["native/inspector-panel"] else nil) or kit.caption("Panel unavailable.")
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
