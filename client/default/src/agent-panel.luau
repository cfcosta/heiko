--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

local function events_count_label(count: number): string
	if count == 0 then
		return "no events"
	elseif count == 1 then
		return "1 event"
	end
	return string.format("%d events", count)
end

local function version_state_label(state: heiko.AgentVersionState): (string, "good" | "bad" | "neutral")
	if state == "live" then
		return "live", "good"
	elseif state == "failed" then
		return "never live", "bad"
	end
	return "one before", "neutral"
end

local function resolve_panel(view: heiko.AgentPanel, window: heiko.Window?): any
	if window ~= nil and (window :: any).state ~= nil and (window :: any).state.agent_panel ~= nil then
		return (window :: any).state.agent_panel
	end
	return view
end

local function render_banner(
	view: heiko.AgentPanel,
	window: heiko.Window,
	_nav: heiko.Navigation
): heiko.Piece
	local data = resolve_panel(view, window)
	local compact = window.viewport.width < 720
	local meta = string.format("%s · %s effort", data.model, data.effort)
	if data.queued > 0 then
		meta = string.format("%s · %s waiting", meta, events_count_label(data.queued))
	end

	local controls: { heiko.Piece } = {}
	if compact and data.waits > 0 and data.can_open_details then
		table.insert(
			controls,
			ui.style(
				ui.button(
					string.format("%d for you", data.waits),
					{ kind = "agent_panel_open_details" },
					"agent-panel-open-details"
				),
				{ tone = "info" }
			)
		)
	end

	if data.can_resume then
		table.insert(
			controls,
			ui.button(
				"Resume",
				{ kind = "agent_panel_resume", agent = data.agent },
				"agent-panel-resume-" .. data.agent
			)
		)
	elseif data.can_pause then
		table.insert(
			controls,
			ui.button(
				"Pause",
				{ kind = "agent_panel_pause", agent = data.agent },
				"agent-panel-pause-" .. data.agent
			)
		)
	end

	local identity = ui.style(
		ui.row({
			kit.body(data.agent_name, kit.status_tone(data.status)),
			ui.badge(data.status_label, data.status == "at_cap" or data.status == "broken"),
		}),
		{ spacing = "small" }
	)

	if compact then
		local lines: { heiko.Piece } = {
			identity,
			kit.caption(meta),
		}
		if #controls > 0 then
			table.insert(lines, kit.row(controls, "small"))
		end
		return {
			piece = "stack",
			key = "agent-panel-banner",
			children = {
				kit.stack(lines, "small"),
			},
		}
	end

	local row_items: { heiko.Piece } = {
		identity,
		kit.caption(meta),
	}
	for _, control in controls do
		table.insert(row_items, control)
	end
	return {
		piece = "stack",
		key = "agent-panel-banner",
		children = {
			kit.row(row_items, "small"),
		},
	}
end

local function render_event_card(card: heiko.AgentEventCard, compact: boolean): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				kit.body(events_count_label(card.count)),
				kit.caption(card.span),
			}),
			{ spacing = "small" }
		),
	}

	for _, ev in card.events do
		local head_line = ui.style(
			ui.row({
				kit.caption(ev.kind, "info"),
				kit.caption(ev.trigger),
				kit.caption(ev.time),
			}),
			{ spacing = "small" }
		)
		if compact then
			local ev_lines: { heiko.Piece } = {
				head_line,
				kit.caption(ev.id),
			}
			if ev.data_preview ~= "" then
				table.insert(ev_lines, kit.caption(ev.data_preview))
			end
			table.insert(items, kit.stack(ev_lines, "none"))
		else
			local ev_lines: { heiko.Piece } = {
				ui.style(
					ui.row({
						kit.caption(ev.kind, "info"),
						kit.caption(ev.trigger),
						kit.caption(ev.id),
						kit.caption(ev.time),
					}),
					{ spacing = "small" }
				),
			}
			if ev.data_preview ~= "" then
				table.insert(ev_lines, kit.caption(ev.data_preview))
			end
			table.insert(items, kit.stack(ev_lines, "none"))
		end
	end

	return kit.stack(items, "small")
end

local function render_events(view: heiko.AgentPanel, window: heiko.Window): heiko.Piece
	local data = resolve_panel(view, window)
	if #data.latest_events == 0 then
		return ui.stack({})
	end
	local compact = window.viewport.width < 720
	local cards: { heiko.Piece } = {}
	for _, card in data.latest_events do
		table.insert(cards, render_event_card(card, compact))
	end
	return {
		piece = "stack",
		key = "agent-panel-events",
		children = {
			kit.stack(cards, "small"),
		},
	}
end

local function render_versions(versions: { heiko.AgentVersionRow }): heiko.Piece
	local items: { heiko.Piece } = {
		kit.heading("Versions"),
	}
	for _, version in versions do
		local label, tone = version_state_label(version.state)
		local row_lines: { heiko.Piece } = {
			ui.style(
				ui.row({
					kit.caption(label, tone),
					kit.body(version.summary),
					kit.caption(version.commit_short),
				}),
				{ spacing = "small" }
			),
		}
		if version.total_tests > 0 then
			local test_tone: "good" | "bad" = if version.passed_tests == version.total_tests
				then "good"
				else "bad"
			table.insert(
				row_lines,
				ui.style(
					ui.text(string.format("%d of %d tests", version.passed_tests, version.total_tests)),
					{ text = "caption", tone = test_tone }
				)
			)
		end
		table.insert(items, kit.stack(row_lines, "none"))
	end
	return kit.stack(items, "small")
end

export type InspectorSlots = {
	notices: heiko.Piece?,
	wakes: heiko.Piece?,
	keys: heiko.Piece?,
}

local function render_inspector(
	view: heiko.AgentPanel,
	window: heiko.Window,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren,
	slots: InspectorSlots?
): heiko.Piece
	local data = resolve_panel(view, window)
	local sections: { heiko.Piece } = {}

	if slots ~= nil and slots.notices ~= nil then
		table.insert(sections, slots.notices)
	end

	local allowance_tone: "warn" | "neutral" = if data.status == "at_cap" then "warn" else "neutral"
	local today_items: { heiko.Piece } = {
		kit.heading("Today"),
		ui.style(
			ui.text(
				string.format(
					"%s of today's allowance (%d/%d)",
					data.allowance_percent,
					data.allowance_lit,
					data.allowance_total
				)
			),
			{ text = "caption", tone = allowance_tone }
		),
	}
	if data.can_allow_more then
		table.insert(
			today_items,
			ui.style(
				ui.button(
					"Allow as much again today",
					{ kind = "agent_panel_allow_more", agent = data.agent },
					"agent-panel-allow-more-" .. data.agent
				),
				{ tone = "info" }
			)
		)
	end
	table.insert(sections, kit.stack(today_items, "small"))

	if slots ~= nil and slots.wakes ~= nil then
		table.insert(sections, slots.wakes)
	end

	if slots ~= nil and slots.keys ~= nil then
		table.insert(sections, slots.keys)
	end

	if #data.versions > 0 then
		table.insert(sections, render_versions(data.versions))
	end

	if type(data.sandbox_warning) == "string" and #data.sandbox_warning > 0 then
		table.insert(
			sections,
			ui.style(
				ui.stack({
					kit.heading("Commands"),
					kit.caption(data.sandbox_warning, "warn"),
				}),
				{ spacing = "small" }
			)
		)
	end

	if type(data.broken_error) == "string" and #data.broken_error > 0 then
		table.insert(
			sections,
			ui.style(
				ui.stack({
					kit.heading("Broken"),
					kit.caption(data.broken_error, "bad"),
				}),
				{ spacing = "small" }
			)
		)
	end

	return {
		piece = "stack",
		key = "agent-panel-inspector",
		children = {
			kit.stack(sections, "normal"),
		},
	}
end

local function render(
	view: heiko.AgentPanel,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local data = resolve_panel(view, window)
	local items: { heiko.Piece } = {
		render_banner(data, window, nav),
		render_inspector(data, window, nav, children),
	}
	if #data.latest_events > 0 then
		table.insert(items, render_events(data, window))
	end
	return kit.stack(items, "normal")
end

return table.freeze({
	render_banner = render_banner,
	render_inspector = render_inspector,
	render_event_card = render_event_card,
	render_events = render_events,
	render = render,
})
