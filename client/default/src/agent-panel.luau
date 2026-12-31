--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local overview = require("./agents-overview")
local notices = require("./agents-notices")
local ui = heiko.ui

export type EventCard = {
	kind: "events",
	span: string,
	events: { string },
	omitted: number,
}
export type Panel = {
	agent_name: string,
	agent: string,
	status: overview.Status,
	status_label: string,
	model: string,
	effort: string,
	queued: number,
	waits: number,
	allowance: overview.AllowanceMeter,
	delivery: "pause" | "resume",
	sandbox_warning: string?,
	broken_error: string?,
}

export type Page = { page: "overview", overview: overview.View, notices: notices.View? }
	| { page: "notices", notices: notices.View }
	| { page: "panel", panel: Panel, notices: notices.View?, wakes: heiko.AgentWakes }
	| { page: "wakes", wakes: heiko.AgentWakes }

local function events_count_label(count: number): string
	if count == 0 then
		return "no events"
	elseif count == 1 then
		return "1 event"
	end
	return string.format("%d events", count)
end

local function drawer_anchor(window: heiko.Window): string?
	local state = window.state
	local agents: Page? = state.agents
	local panel = if agents and agents.page == "panel" then agents.panel else nil
	local inspector: { placement: string }? = state.inspector
	if panel and panel.waits > 0 and inspector and inspector.placement == "drawer" then
		return "agent-panel-open-details"
	end
	return nil
end

local function render_banner(data: Panel, window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local compact = window.viewport.width < 720
	local controls: { heiko.Piece } = {}
	local anchor = drawer_anchor(window)
	if anchor then
		table.insert(
			controls,
			ui.style(
				ui.button(
					string.format("%d for you", data.waits),
					{ kind = "open_overlay", id = kit.INSPECTOR_DRAWER },
					anchor
				),
				{ tone = "info" }
			)
		)
	end

	table.insert(
		controls,
		ui.button(
			if data.delivery == "resume" then "Resume" else "Pause",
			{ kind = "agent_panel_delivery", agent = data.agent, delivery = data.delivery },
			"agent-panel-" .. data.delivery .. "-" .. data.agent
		)
	)

	local identity = ui.style(
		ui.row({
			kit.body(data.agent_name, kit.status_tone(data.status)),
			ui.badge(data.status_label, data.status == "at_cap" or data.status == "broken"),
		}),
		{ spacing = "small" }
	)

	local items = { identity }
	if data.queued > 0 then
		table.insert(items, kit.caption(events_count_label(data.queued) .. " waiting"))
	end
	if compact then
		table.insert(items, kit.row(controls, "small"))
	else
		for _, control in controls do
			table.insert(items, control)
		end
	end
	return {
		piece = "stack",
		key = "agent-panel-banner",
		children = { if compact then kit.stack(items, "small") else kit.row(items, "small") },
	}
end

local function render_event_card(card: EventCard): heiko.Piece
	local span = kit.non_empty(card.span)
	if #card.events == 1 and card.omitted == 0 then
		local parts: { heiko.Piece } = { kit.caption(card.events[1], "info") }
		if span then
			table.insert(parts, kit.caption(span))
		end
		return kit.row(parts, "small")
	end
	local header: { heiko.Piece } = { kit.body(events_count_label(#card.events + card.omitted)) }
	if span then
		table.insert(header, kit.caption(span))
	end
	local items: { heiko.Piece } = {
		kit.row(header, "small"),
	}
	for _, label in card.events do
		table.insert(items, kit.caption(label, "info"))
	end
	if card.omitted > 0 then
		table.insert(items, kit.caption(string.format("+ %d more", card.omitted)))
	end
	return kit.stack(items, "small")
end

export type InspectorSlots = {
	notices: heiko.Piece?,
	wakes: heiko.Piece?,
	keys: heiko.Piece?,
}

local function render_inspector(
	data: Panel,
	_window: heiko.Window,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren,
	slots: InspectorSlots?
): heiko.Piece
	local sections: { heiko.Piece } = {}

	if slots ~= nil and slots.notices ~= nil then
		table.insert(sections, slots.notices)
	end

	local allowance_tone: kit.Tone = if data.status == "at_cap" then "warn" else "neutral"
	local allowance_fraction = if data.allowance.total > 0 then data.allowance.lit / data.allowance.total else 0
	local today_items: { heiko.Piece } = {
		kit.heading("Today"),
		kit.caption(data.model .. " · " .. data.effort .. " effort"),
		kit.bars(
			string.format(
				"%s of today's allowance (%d/%d)",
				data.allowance.percent,
				data.allowance.lit,
				data.allowance.total
			),
			allowance_fraction,
			{
				ticks = math.max(1, data.allowance.total),
				tone = allowance_tone,
			}
		),
	}
	if data.allowance.extend then
		table.insert(
			today_items,
			ui.style(
				ui.button(
					"Allow as much again today",
					{ kind = "agents_allow_more", agent = data.agent, expected = data.allowance.extend },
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

	if data.sandbox_warning then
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

	if data.broken_error then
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

return table.freeze({
	render_banner = render_banner,
	render_inspector = render_inspector,
	drawer_anchor = drawer_anchor,
	render_event_card = render_event_card,
})
