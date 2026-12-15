--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function status_tone(status: heiko.AgentPanelStatus): "neutral" | "good" | "warn" | "bad" | "info"
	if status == "working" then
		return "info"
	elseif status == "paused" or status == "at_cap" then
		return "warn"
	elseif status == "broken" then
		return "bad"
	end
	return "neutral"
end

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
			ui.style(ui.text(data.agent), { text = "body", tone = status_tone(data.status) }),
			ui.badge(data.status_label, data.status == "at_cap" or data.status == "broken"),
		}),
		{ spacing = "small" }
	)

	if compact then
		local lines: { heiko.Piece } = {
			identity,
			ui.style(ui.text(meta), { text = "caption" }),
		}
		if #controls > 0 then
			table.insert(lines, ui.style(ui.row(controls), { spacing = "small" }))
		end
		return {
			piece = "stack",
			key = "agent-panel-banner",
			children = {
				ui.style(ui.stack(lines), { spacing = "small" }),
			},
		}
	end

	local row_items: { heiko.Piece } = {
		identity,
		ui.style(ui.text(meta), { text = "caption" }),
	}
	for _, control in controls do
		table.insert(row_items, control)
	end
	return {
		piece = "stack",
		key = "agent-panel-banner",
		children = {
			ui.style(ui.row(row_items), { spacing = "small" }),
		},
	}
end

local function render_event_card(card: heiko.AgentEventCard, compact: boolean): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				ui.style(ui.text(events_count_label(card.count)), { text = "body" }),
				ui.style(ui.text(card.span), { text = "caption" }),
			}),
			{ spacing = "small" }
		),
	}

	for _, ev in card.events do
		local head_line = ui.style(
			ui.row({
				ui.style(ui.text(ev.kind), { text = "caption", tone = "info" }),
				ui.style(ui.text(ev.trigger), { text = "caption" }),
				ui.style(ui.text(ev.time), { text = "caption" }),
			}),
			{ spacing = "small" }
		)
		if compact then
			local ev_lines: { heiko.Piece } = {
				head_line,
				ui.style(ui.text(ev.id), { text = "caption" }),
			}
			if ev.data_preview ~= "" then
				table.insert(ev_lines, ui.style(ui.text(ev.data_preview), { text = "caption" }))
			end
			table.insert(items, ui.style(ui.stack(ev_lines), { spacing = "none" }))
		else
			local ev_lines: { heiko.Piece } = {
				ui.style(
					ui.row({
						ui.style(ui.text(ev.kind), { text = "caption", tone = "info" }),
						ui.style(ui.text(ev.trigger), { text = "caption" }),
						ui.style(ui.text(ev.id), { text = "caption" }),
						ui.style(ui.text(ev.time), { text = "caption" }),
					}),
					{ spacing = "small" }
				),
			}
			if ev.data_preview ~= "" then
				table.insert(ev_lines, ui.style(ui.text(ev.data_preview), { text = "caption" }))
			end
			table.insert(items, ui.style(ui.stack(ev_lines), { spacing = "none" }))
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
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
			ui.style(ui.stack(cards), { spacing = "small" }),
		},
	}
end

local function render_versions(versions: { heiko.AgentVersionRow }): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.text("Versions"), { text = "heading" }),
	}
	for _, version in versions do
		local label, tone = version_state_label(version.state)
		local row_lines: { heiko.Piece } = {
			ui.style(
				ui.row({
					ui.style(ui.text(label), { text = "caption", tone = tone }),
					ui.style(ui.text(version.summary), { text = "body" }),
					ui.style(ui.text(version.commit_short), { text = "caption" }),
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
		table.insert(items, ui.style(ui.stack(row_lines), { spacing = "none" }))
	end
	return ui.style(ui.stack(items), { spacing = "small" })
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
		ui.style(ui.text("Today"), { text = "heading" }),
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
	table.insert(sections, ui.style(ui.stack(today_items), { spacing = "small" }))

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
					ui.style(ui.text("Commands"), { text = "heading" }),
					ui.style(ui.text(data.sandbox_warning), { text = "caption", tone = "warn" }),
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
					ui.style(ui.text("Broken"), { text = "heading" }),
					ui.style(ui.text(data.broken_error), { text = "caption", tone = "bad" }),
				}),
				{ spacing = "small" }
			)
		)
	end

	return {
		piece = "stack",
		key = "agent-panel-inspector",
		children = {
			ui.style(ui.stack(sections), { spacing = "normal" }),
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
	return ui.style(ui.stack(items), { spacing = "normal" })
end

return table.freeze({
	render_banner = render_banner,
	render_inspector = render_inspector,
	render_event_card = render_event_card,
	render_events = render_events,
	render = render,
})
