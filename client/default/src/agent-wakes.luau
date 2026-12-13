--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_trigger_row(row: heiko.AgentWakeTriggerRow): heiko.Piece
	local kind_tone: "info" | "bad" = if row.error then "bad" else "info"
	local top_items: { heiko.Piece } = {
		ui.style(ui.text(row.kind_label), { text = "caption", tone = kind_tone }),
		ui.text(row.label),
	}
	if row.connection and row.connection ~= "" then
		local conn_tone: "good" | "neutral" = if row.live == true then "good" else "neutral"
		table.insert(
			top_items,
			ui.style(ui.text(row.connection), { text = "caption", tone = conn_tone })
		)
	end

	local lines: { heiko.Piece } = {
		ui.style(ui.row(top_items), { spacing = "small" }),
	}
	if row.error and row.error ~= "" then
		table.insert(
			lines,
			ui.style(ui.text(row.error), { text = "caption", tone = "bad" })
		)
	end
	return ui.style(ui.stack(lines), { spacing = "none" })
end

local function render_scheduled_controls(
	row: heiko.AgentWakeScheduledRow,
	confirming: string?,
	nav: heiko.Navigation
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
					nav.agent_wakes({
						kind = "confirm_unschedule",
						agent = row.agent,
						name = row.name,
					}),
					"agent-wake-confirm-" .. row.agent .. "-" .. row.name
				),
				{ tone = "bad" }
			),
			ui.button(
				"Keep",
				nav.agent_wakes({ kind = "cancel_confirm" }),
				"agent-wake-keep-" .. row.agent .. "-" .. row.name
			),
		}
	end

	return {
		ui.button(
			"Cancel",
			nav.agent_wakes({
				kind = "request_unschedule",
				agent = row.agent,
				name = row.name,
			}),
			"agent-wake-cancel-" .. row.agent .. "-" .. row.name
		),
	}
end

local function render_scheduled_row(
	row: heiko.AgentWakeScheduledRow,
	confirming: string?,
	compact: boolean,
	nav: heiko.Navigation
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
	if row.note and row.note ~= "" then
		table.insert(details, ui.style(ui.text(row.note), { text = "caption", tone = "neutral" }))
	end

	local controls = render_scheduled_controls(row, confirming, nav)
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
	nav: heiko.Navigation
): heiko.Piece
	local compact = window.viewport.width < 720
	local rows: { heiko.Piece } = {}

	if #view.triggers == 0 and #view.scheduled == 0 then
		table.insert(
			rows,
			ui.style(ui.text("Nothing yet."), { text = "caption", tone = "neutral" })
		)
	else
		for _, trigger in view.triggers do
			table.insert(rows, render_trigger_row(trigger))
		end
		for _, scheduled in view.scheduled do
			table.insert(rows, render_scheduled_row(scheduled, view.confirming, compact, nav))
		end
	end

	if view.placement == "full_page" then
		local header_items: { heiko.Piece } = {}
		if view.can_go_back then
			table.insert(
				header_items,
				ui.button("Back", nav.agent_wakes({ kind = "back" }), "agent-wakes-back")
			)
		end
		table.insert(
			header_items,
			ui.style(ui.text(view.agent .. " / What wakes it"), { text = "heading" })
		)
		if view.total_count > 0 then
			table.insert(
				header_items,
				ui.style(ui.text(tostring(view.total_count)), { text = "caption" })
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
	if view.total_count > 0 then
		table.insert(
			preview_head,
			ui.style(ui.text(tostring(view.total_count)), { text = "caption" })
		)
	end
	if view.can_open_full then
		table.insert(
			preview_head,
			ui.button(
				"See all",
				nav.agent_wakes({
					kind = "open_full",
					project_id = view.project_id,
				}),
				"agent-wakes-open-full-" .. view.project_id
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
