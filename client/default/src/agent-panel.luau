--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local overview = require("./agents-overview")
local notices = require("./agents-notices")
local ui = heiko.ui

export type EventCard = {
	kind: "events",
	span: string,
	events: { { heading: string, id: string, preview: string } },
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
	| { page: "inbox", notices: notices.View }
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
	local meta = string.format("%s · %s effort", data.model, data.effort)
	if data.queued > 0 then
		meta = string.format("%s · %s waiting", meta, events_count_label(data.queued))
	end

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

	if compact then
		local lines: { heiko.Piece } = {
			identity,
			kit.caption(meta),
		}
		table.insert(lines, kit.row(controls, "small"))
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

local function render_event_card(card: EventCard): heiko.Piece
	local items: { heiko.Piece } = {
		kit.row({ kit.body(events_count_label(#card.events + card.omitted)), kit.caption(card.span) }, "small"),
	}
	for _, event in card.events do
		local lines = {
			kit.caption(event.heading, "info"),
			kit.caption(event.id),
		}
		if event.preview ~= "" then
			table.insert(lines, kit.caption(event.preview))
		end
		table.insert(items, kit.stack(lines, "none"))
	end
	if card.omitted > 0 then
		table.insert(items, kit.caption(string.format("%d more", card.omitted)))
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

	local allowance_tone: "warn" | "neutral" = if data.status == "at_cap" then "warn" else "neutral"
	local today_items: { heiko.Piece } = {
		kit.heading("Today"),
		ui.style(
			ui.text(
				string.format(
					"%s of today's allowance (%d/%d)",
					data.allowance.percent,
					data.allowance.lit,
					data.allowance.total
				)
			),
			{ text = "caption", tone = allowance_tone }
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
