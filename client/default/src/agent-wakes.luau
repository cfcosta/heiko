--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render_trigger_row(row: heiko.AgentWakeTriggerRow): heiko.Piece
	local has_error = type(row.error) == "string" and #row.error > 0
	local kind_tone: "info" | "bad" = if has_error then "bad" else "info"
	local top_items: { heiko.Piece } = {
		kit.caption(row.kind_label, kind_tone),
		ui.text(row.label),
	}
	if type(row.connection) == "string" and #row.connection > 0 then
		local conn_tone: "good" | "neutral" = if row.live == true then "good" else "neutral"
		table.insert(
			top_items,
			kit.caption(row.connection, conn_tone)
		)
	end

	local lines: { heiko.Piece } = {
		kit.row(top_items, "small"),
	}
	if has_error then
		table.insert(
			lines,
			kit.caption(row.error :: string, "bad")
		)
	end
	return kit.stack(lines, "none")
end

local function render_scheduled_controls(
	row: heiko.AgentWakeScheduledRow,
	confirming: string?
): { heiko.Piece }
	if row.pending then
		return {
			kit.caption("Cancelling...", "info"),
		}
	end

	if confirming == row.name then
		return {
			ui.style(
				ui.button(
					"Confirm cancel",
					{
						kind = "agent_wakes_confirm_unschedule",
						agent = row.agent,
						name = row.name,
					},
					"agent-wake-confirm-" .. row.agent .. "-" .. row.name
				),
				{ tone = "bad" }
			),
			ui.button(
				"Keep",
				{ kind = "agent_wakes_cancel_confirm" },
				"agent-wake-keep-" .. row.agent .. "-" .. row.name
			),
		}
	end

	return {
		ui.button(
			"Cancel",
			{
				kind = "agent_wakes_request_unschedule",
				agent = row.agent,
				name = row.name,
			},
			"agent-wake-cancel-" .. row.agent .. "-" .. row.name
		),
	}
end

local function render_scheduled_row(
	row: heiko.AgentWakeScheduledRow,
	confirming: string?,
	compact: boolean
): heiko.Piece
	local kind_label = if row.repeats then "repeats" else "once"
	local details: { heiko.Piece } = {
		ui.style(
			ui.row({
				kit.caption(kind_label, "info"),
				ui.text(row.name),
			}),
			{ spacing = "small" }
		),
	}
	if type(row.note) == "string" and #row.note > 0 then
		table.insert(details, kit.caption(row.note, "neutral"))
	end

	local controls = render_scheduled_controls(row, confirming)
	if compact then
		local items: { heiko.Piece } = {
			kit.stack(details, "none"),
			kit.row(controls, "small"),
		}
		return kit.stack(items, "small")
	end

	return ui.style(
		ui.row({
			kit.stack(details, "none"),
			kit.row(controls, "small"),
		}),
		{ spacing = "normal" }
	)
end

local function render(
	view: heiko.AgentWakes,
	window: heiko.Window,
	_nav: heiko.Navigation
): heiko.Piece
	local data: any = if window ~= nil and (window :: any).state ~= nil and (window :: any).state.agent_wakes ~= nil
		then (window :: any).state.agent_wakes
		else view
	local compact = window.viewport.width < 720
	local rows: { heiko.Piece } = {}

	if #data.triggers == 0 and #data.scheduled == 0 then
		table.insert(
			rows,
			kit.caption("Nothing yet.", "neutral")
		)
	else
		for _, trigger in data.triggers do
			table.insert(rows, render_trigger_row(trigger))
		end
		local confirming: string? = if type(data.confirming) == "string" and #data.confirming > 0
			then data.confirming
			else nil
		for _, scheduled in data.scheduled do
			table.insert(rows, render_scheduled_row(scheduled, confirming, compact))
		end
	end

	if data.placement == "full_page" then
		local header_items: { heiko.Piece } = {}
		if data.can_go_back then
			table.insert(
				header_items,
				ui.button("Back", { kind = "agent_wakes_back" }, "agent-wakes-back")
			)
		end
		table.insert(
			header_items,
			kit.heading(data.agent_name .. " / What wakes it")
		)
		if data.total_count > 0 then
			table.insert(
				header_items,
				kit.caption(tostring(data.total_count))
			)
		end
		local header = if compact
			then kit.stack(header_items, "small")
			else kit.row(header_items, "normal")
		return ui.with_header(header, kit.stack(rows, "small"))
	end

	local preview_head: { heiko.Piece } = {
		kit.heading("What wakes it"),
	}
	if data.total_count > 0 then
		table.insert(
			preview_head,
			kit.caption(tostring(data.total_count))
		)
	end
	if data.can_open_full then
		table.insert(
			preview_head,
			ui.button(
				"See all",
				{
					kind = "agent_wakes_open_full",
					project_id = data.project_id,
				},
				"agent-wakes-open-full-" .. data.project_id
			)
		)
	end

	local sections: { heiko.Piece } = {
		kit.row(preview_head, "small"),
	}
	for _, row in rows do
		table.insert(sections, row)
	end
	return kit.stack(sections, "small")
end

return table.freeze({ render = render })
