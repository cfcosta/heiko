--!strict

local heiko = require("heiko")
local ui = heiko.ui
local registry = require("ui-registry")
local kit = require("ui-kit")

local DRAWER = "inspector-drawer"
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
		ui.row({ ui.style(ui.text(label), { text = "caption" }) }),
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
	local chrome = if window and window.state and window.state.run_chrome ~= nil
		then window.state.run_chrome
		else window.run_chrome

	if details ~= nil then
		local status_style: heiko.Style = { text = "body", mark = kit.run_group(details.status) }
		local meta_items: { heiko.Piece } = {
			meta_row("Status", ui.style(ui.text(kit.run_label(details.status)), status_style)),
			meta_row("Turn", ui.style(ui.text(tostring(details.turns)), { text = "body" })),
			meta_row("Model", ui.badge(details.model)),
			meta_row("Mode", ui.badge(details.mode)),
			meta_row("Agent", ui.style(ui.text(details.agent), { text = "body" })),
		}
		if type(details.started) == "string" and #details.started > 0 then
			table.insert(
				meta_items,
				meta_row("Started", ui.style(ui.text(details.started), { text = "body" }))
			)
		end
		if type(details.error) == "string" and #details.error > 0 then
			table.insert(
				meta_items,
				ui.style(ui.text("Error · " .. details.error), { text = "caption", tone = "bad" })
			)
		end
		table.insert(sections, ui.style(ui.stack(meta_items), { spacing = "normal" }))

		local repo_items: { heiko.Piece } = {}
		if #details.repositories == 0 then
			table.insert(repo_items, meta_row("Repositories", ui.style(ui.text("None"), { text = "caption" })))
		else
			table.insert(repo_items, ui.style(ui.text("Repositories"), { text = "caption" }))
			for _, repo in details.repositories do
				table.insert(repo_items, ui.style(ui.text(repo), { text = "body", icon = "fork" }))
			end
		end
		if
			chrome ~= nil
			and chrome.available
			and type(chrome.branch) == "string"
			and #chrome.branch > 0
			and chrome.branch ~= "main"
			and chrome.branch ~= "master"
		then
			table.insert(repo_items, meta_row("Branch", ui.badge(chrome.branch)))
		end
		table.insert(sections, ui.style(ui.stack(repo_items), { spacing = "small" }))

		local context_style: heiko.Style = { text = "body" }
		if parse_tokens(details.tokens) > 0 then
			context_style.meter = context_meter(details.tokens)
		end
		table.insert(
			sections,
			ui.style(
				ui.stack({
					ui.style(ui.text("Context"), { text = "caption" }),
					ui.style(ui.text(details.tokens .. " tokens"), context_style),
				}),
				{ spacing = "small" }
			)
		)

		if details.limits ~= nil and #details.limits > 0 then
			local limit_items: { heiko.Piece } = {
				ui.style(ui.text("Limits"), { text = "caption" }),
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
			table.insert(sections, ui.style(ui.stack(limit_items), { spacing = "small" }))
		end
	end

	local content = ui.style(ui.stack(sections), { spacing = "large" })

	local details_action: any = if insp.placement == "drawer"
		then nav.dismiss_overlay(DRAWER)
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
			ui.style(ui.text(tostring(insp.event_count)), { text = "caption" }),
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
			table.insert(footer_items, ui.style(ui.text("No events yet."), { text = "caption" }))
		else
			for _, ev in insp.events do
				table.insert(footer_items, ui.style(ui.text(ev.text), { text = "caption" }))
			end
		end
	end

	return ui.with_footer(content, ui.style(ui.stack(footer_items), { spacing = "small" }))
end

local function render_panel(
	insp_arg: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local insp = if window and window.state and window.state.inspector ~= nil
		then window.state.inspector
		else insp_arg
	if not insp.open then
		return ui.style(ui.text("Details"), { text = "caption" })
	end

	local registered_tabs = registry.inspector_tabs(window)
	local merged_tabs: { { id: string, title: string } } = {}
	local seen_tabs: { [string]: boolean } = { details = true }
	for _, tab in insp.tabs do
		if not seen_tabs[tab.id] then
			seen_tabs[tab.id] = true
			table.insert(merged_tabs, { id = tab.id, title = tab.title })
		end
	end
	for _, tab in registered_tabs do
		if not seen_tabs[tab.id] then
			seen_tabs[tab.id] = true
			table.insert(merged_tabs, { id = tab.id, title = tab.title })
		end
	end

	local header: heiko.Piece? = nil
	if insp.placement == "drawer" then
		local drawer_row = ui.style(
			ui.row({
				ui.style(ui.text("Details"), { text = "heading" }),
				ui.style(
					ui.button("Close", nav.dismiss_overlay(DRAWER), "inspector-close-btn"),
					{ variant = "ghost" }
				),
			}),
			{ justify = "between", align = "center", spacing = "small" }
		)
		if #merged_tabs > 0 then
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
			for _, tab in merged_tabs do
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
					ui.style(ui.row(tab_buttons), { spacing = "small" }),
				}),
				{ spacing = "small" }
			)
		else
			header = drawer_row
		end
	elseif #merged_tabs > 0 then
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
		for _, tab in merged_tabs do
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
		header = ui.style(ui.row(tab_buttons), { spacing = "small" })
	end

	local body: heiko.Piece
	if insp.selected == "details" then
		body = detail_body(insp, window, nav)
		local slot_ctx = { navigation = nav, children = children }
		for _, header_piece in registry.slot("inspector.details", window, slot_ctx) do
			body = ui.with_header(header_piece, body)
		end
	else
		local tab_piece: heiko.Piece? = nil
		local slot_ctx = { navigation = nav, children = children }
		for _, tab in registered_tabs do
			if tab.id == insp.selected then
				tab_piece = tab.render(window, slot_ctx)
				break
			end
		end
		if tab_piece ~= nil then
			body = tab_piece
		elseif insp.has_panel_body then
			body = children["native/inspector-panel"]
				or ui.style(ui.text("Panel unavailable."), { text = "caption" })
		else
			body = ui.style(ui.text("Panel unavailable."), { text = "caption" })
		end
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
		label = "Run details",
		kind = "drawer",
		content = render_panel(insp, window, nav, children),
	})
end

local function render_toggle(insp_arg: any, nav: heiko.Navigation, window: any?): heiko.Piece
	local insp = if window and window.state and window.state.inspector ~= nil
		then window.state.inspector
		else insp_arg
	local action: any = if insp.placement == "drawer"
		then nav.open_overlay(DRAWER)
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
