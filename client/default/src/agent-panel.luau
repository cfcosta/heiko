--!strict

local heiko = require("heiko")
local ui = heiko.ui

local WAKES_SLOT = "native/agent-wakes-preview"
local KEYS_SLOT = "native/agent-keys-preview"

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

local function render_banner(
	view: heiko.AgentPanel,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local meta = string.format("%s · %s effort", view.model, view.effort)
	if view.queued > 0 then
		meta = string.format("%s · %s waiting", meta, events_count_label(view.queued))
	end

	local controls: { heiko.Piece } = {}
	if compact and view.waits > 0 and view.can_open_details then
		table.insert(
			controls,
			ui.style(
				ui.button(
					string.format("%d for you", view.waits),
					nav.agent_panel({ kind = "open_details" }),
					"agent-panel-open-details"
				),
				{ tone = "info" }
			)
		)
	end

	if view.can_resume then
		table.insert(
			controls,
			ui.button(
				"Resume",
				nav.agent_panel({ kind = "resume", agent = view.agent }),
				"agent-panel-resume-" .. view.agent
			)
		)
	elseif view.can_pause then
		table.insert(
			controls,
			ui.button(
				"Pause",
				nav.agent_panel({ kind = "pause", agent = view.agent }),
				"agent-panel-pause-" .. view.agent
			)
		)
	end

	local identity = ui.style(
		ui.row({
			ui.style(ui.text(view.agent), { text = "body", tone = status_tone(view.status) }),
			ui.badge(view.status_label, view.status == "at_cap" or view.status == "broken"),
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
	if #view.latest_events == 0 then
		return ui.stack({})
	end
	local compact = window.viewport.width < 720
	local cards: { heiko.Piece } = {}
	for _, card in view.latest_events do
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
	_window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	slots: InspectorSlots?
): heiko.Piece
	local sections: { heiko.Piece } = {}

	if slots ~= nil and slots.notices ~= nil then
		table.insert(sections, slots.notices)
	end

	local allowance_tone: "warn" | "neutral" = if view.status == "at_cap" then "warn" else "neutral"
	local today_items: { heiko.Piece } = {
		ui.style(ui.text("Today"), { text = "heading" }),
		ui.style(
			ui.text(
				string.format(
					"%s of today's allowance (%d/%d)",
					view.allowance_percent,
					view.allowance_lit,
					view.allowance_total
				)
			),
			{ text = "caption", tone = allowance_tone }
		),
	}
	if view.can_allow_more then
		table.insert(
			today_items,
			ui.style(
				ui.button(
					"Allow as much again today",
					nav.agent_panel({ kind = "allow_more", agent = view.agent }),
					"agent-panel-allow-more-" .. view.agent
				),
				{ tone = "info" }
			)
		)
	end
	table.insert(sections, ui.style(ui.stack(today_items), { spacing = "small" }))

	if slots ~= nil and slots.wakes ~= nil then
		table.insert(sections, slots.wakes)
	elseif view.has_wakes_slot then
		local wakes_child = children[WAKES_SLOT]
		if wakes_child ~= nil then
			table.insert(sections, wakes_child)
		end
	end

	if slots ~= nil and slots.keys ~= nil then
		table.insert(sections, slots.keys)
	elseif view.has_keys_slot then
		local keys_child = children[KEYS_SLOT]
		if keys_child ~= nil then
			table.insert(sections, keys_child)
		end
	end

	if #view.versions > 0 then
		table.insert(sections, render_versions(view.versions))
	end

	if view.sandbox_warning ~= nil and view.sandbox_warning ~= "" then
		table.insert(
			sections,
			ui.style(
				ui.stack({
					ui.style(ui.text("Commands"), { text = "heading" }),
					ui.style(ui.text(view.sandbox_warning), { text = "caption", tone = "warn" }),
				}),
				{ spacing = "small" }
			)
		)
	end

	if view.broken_error ~= nil and view.broken_error ~= "" then
		table.insert(
			sections,
			ui.style(
				ui.stack({
					ui.style(ui.text("Broken"), { text = "heading" }),
					ui.style(ui.text(view.broken_error), { text = "caption", tone = "bad" }),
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
	local items: { heiko.Piece } = {
		render_banner(view, window, nav),
		render_inspector(view, window, nav, children),
	}
	if #view.latest_events > 0 then
		table.insert(items, render_events(view, window))
	end
	return ui.style(ui.stack(items), { spacing = "normal" })
end

return table.freeze({
	WAKES_SLOT = WAKES_SLOT,
	KEYS_SLOT = KEYS_SLOT,
	render_banner = render_banner,
	render_inspector = render_inspector,
	render_event_card = render_event_card,
	render_events = render_events,
	render = render,
})
