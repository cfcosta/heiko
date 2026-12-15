--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_trigger_row(row: heiko.AgentWakeTriggerRow): heiko.Piece
	local has_error = type(row.error) == "string" and #row.error > 0
	local kind_tone: "info" | "bad" = if has_error then "bad" else "info"
	local top_items: { heiko.Piece } = {
		ui.style(ui.text(row.kind_label), { text = "caption", tone = kind_tone }),
		ui.text(row.label),
	}
	if type(row.connection) == "string" and #row.connection > 0 then
		local conn_tone: "good" | "neutral" = if row.live == true then "good" else "neutral"
		table.insert(
			top_items,
			ui.style(ui.text(row.connection), { text = "caption", tone = conn_tone })
		)
	end

	local lines: { heiko.Piece } = {
		ui.style(ui.row(top_items), { spacing = "small" }),
	}
	if has_error then
		table.insert(
			lines,
			ui.style(ui.text(row.error :: string), { text = "caption", tone = "bad" })
		)
	end
	return ui.style(ui.stack(lines), { spacing = "none" })
end

local function render_scheduled_controls(
	row: heiko.AgentWakeScheduledRow,
	confirming: string?
): { heiko.Piece }
	if row.pending then
		return {
			ui.style(ui.text("Cancelling..."), { text = "caption", tone = "info" }),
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
				ui.style(ui.text(kind_label), { text = "caption", tone = "info" }),
				ui.text(row.name),
			}),
			{ spacing = "small" }
		),
	}
	if type(row.note) == "string" and #row.note > 0 then
		table.insert(details, ui.style(ui.text(row.note), { text = "caption", tone = "neutral" }))
	end

	local controls = render_scheduled_controls(row, confirming)
	if compact then
		local items: { heiko.Piece } = {
			ui.style(ui.stack(details), { spacing = "none" }),
			ui.style(ui.row(controls), { spacing = "small" }),
		}
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	return ui.style(
		ui.row({
			ui.style(ui.stack(details), { spacing = "none" }),
			ui.style(ui.row(controls), { spacing = "small" }),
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
			ui.style(ui.text("Nothing yet."), { text = "caption", tone = "neutral" })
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
			ui.style(ui.text(data.agent .. " / What wakes it"), { text = "heading" })
		)
		if data.total_count > 0 then
			table.insert(
				header_items,
				ui.style(ui.text(tostring(data.total_count)), { text = "caption" })
			)
		end
		local header = if compact
			then ui.style(ui.stack(header_items), { spacing = "small" })
			else ui.style(ui.row(header_items), { spacing = "normal" })
		return ui.with_header(header, ui.style(ui.stack(rows), { spacing = "small" }))
	end

	local preview_head: { heiko.Piece } = {
		ui.style(ui.text("What wakes it"), { text = "heading" }),
	}
	if data.total_count > 0 then
		table.insert(
			preview_head,
			ui.style(ui.text(tostring(data.total_count)), { text = "caption" })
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
		ui.style(ui.row(preview_head), { spacing = "small" }),
	}
	for _, row in rows do
		table.insert(sections, row)
	end
	return ui.style(ui.stack(sections), { spacing = "small" })
end

return table.freeze({ render = render })
