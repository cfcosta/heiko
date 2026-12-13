--!strict

local heiko = require("heiko")
local ui = heiko.ui

local NEEDS_YOU_SLOT = "native/agents-needs-you"

local function status_tone(status: string): "neutral" | "good" | "warn" | "bad" | "info"
	if status == "working" then
		return "info"
	elseif status == "paused" or status == "at_cap" then
		return "warn"
	elseif status == "broken" then
		return "bad"
	end
	return "neutral"
end

local function count_label(total: number): string
	if total == 1 then
		return "1 agent"
	end
	return string.format("%d agents", total)
end

local function waits_label(waits: number): string
	if waits == 1 then
		return "1 needs you"
	end
	return string.format("%d need you", waits)
end

local function render_wakes(wakes: { heiko.AgentsOverviewWake }): { heiko.Piece }
	local items: { heiko.Piece } = {}
	for _, wake in wakes do
		local line = string.format("%s · %s", wake.kind, wake.label)
		table.insert(
			items,
			ui.style(ui.text(line), {
				text = "caption",
				tone = if wake.error then "bad" else "info",
			})
		)
	end
	return items
end

local function render_actions(
	row: heiko.AgentsOverviewRow,
	nav: heiko.Navigation
): { heiko.Piece }
	local actions: { heiko.Piece } = {}
	if row.has_chat then
		table.insert(
			actions,
			ui.button(
				"Open chat",
				nav.agents_overview({ kind = "open_chat", id = row.id }),
				"agent-chat-" .. row.id
			)
		)
	else
		table.insert(
			actions,
			ui.style(ui.text("No chat yet"), { text = "caption", tone = "neutral" })
		)
	end
	if row.project_id ~= nil then
		table.insert(
			actions,
			ui.button(
				"Project",
				nav.agents_overview({ kind = "open_project", id = row.id }),
				"agent-project-" .. row.id
			)
		)
	end
	if row.can_allow_more then
		table.insert(
			actions,
			ui.button(
				"Allow as much again today",
				nav.agents_overview({ kind = "allow_more", id = row.id }),
				"agent-allow-" .. row.id
			)
		)
	end
	return actions
end

local function render_row(
	row: heiko.AgentsOverviewRow,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local tone = status_tone(row.status)
	local head_items: { heiko.Piece } = {
		ui.style(ui.text(row.name), { text = "body", tone = tone }),
		ui.badge(row.status_label, row.allowance_hot),
	}
	if row.caption and row.caption ~= "" then
		table.insert(head_items, ui.style(ui.text(row.caption), { text = "caption" }))
	end
	local head = ui.style(ui.row(head_items), { spacing = "small" })

	local details: { heiko.Piece } = { head }
	if row.purpose ~= "" then
		table.insert(details, ui.style(ui.text(row.purpose), { text = "caption" }))
	end
	if row.sandbox_warning and row.sandbox_warning ~= "" then
		table.insert(
			details,
			ui.style(ui.text(row.sandbox_warning), { text = "caption", tone = "warn" })
		)
	end
	for _, wake_piece in render_wakes(row.wakes) do
		table.insert(details, wake_piece)
	end

	local last_text = if row.last_line and row.last_line ~= ""
		then row.last_line
		else "Nothing yet"
	local allowance_text = string.format(
		"%s of today's allowance",
		row.allowance_percent
	)
	local meta = ui.style(
		ui.stack({
			ui.style(ui.text(last_text), { text = "caption" }),
			ui.style(ui.text(allowance_text), {
				text = "caption",
				tone = if row.allowance_hot then "warn" else "neutral",
			}),
		}),
		{ spacing = "none" }
	)

	local actions = render_actions(row, nav)

	if compact then
		local compact_items: { heiko.Piece } = {
			ui.style(ui.stack(details), { spacing = "none" }),
			meta,
			ui.style(ui.stack(actions), { spacing = "small" }),
		}
		return ui.style(ui.stack(compact_items), { spacing = "small" })
	end

	return ui.style(
		ui.row({
			ui.style(ui.stack(details), { spacing = "none" }),
			meta,
			ui.style(ui.row(actions), { spacing = "small" }),
		}),
		{ spacing = "normal" }
	)
end

local function render(
	view: heiko.AgentsOverview,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	notices_piece: heiko.Piece?
): heiko.Piece
	local compact = window.viewport.width < 720

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Agents"), { text = "heading" }),
	}
	if view.total > 0 then
		table.insert(
			header_items,
			ui.style(ui.text(count_label(view.total)), { text = "caption" })
		)
	end
	if view.waits > 0 then
		table.insert(header_items, ui.badge(waits_label(view.waits), true))
	end
	if view.can_create then
		table.insert(
			header_items,
			ui.button(
				"New agent",
				nav.agents_overview({ kind = "new_agent" }),
				"agents-new"
			)
		)
	end
	local header = if compact
		then ui.style(ui.stack(header_items), { spacing = "small" })
		else ui.style(ui.row(header_items), { spacing = "normal" })

	local sections: { heiko.Piece } = {}
	local needs_you: heiko.Piece? = notices_piece
	if needs_you == nil and view.has_needs_you then
		needs_you = children[NEEDS_YOU_SLOT]
	end
	if needs_you then
		table.insert(sections, needs_you)
		table.insert(
			sections,
			ui.style(ui.text("Every agent"), { text = "caption", tone = "neutral" })
		)
	end

	if #view.rows == 0 then
		table.insert(
			sections,
			ui.style(ui.text("No agents yet."), { tone = "neutral" })
		)
	else
		for _, row in view.rows do
			table.insert(sections, render_row(row, compact, nav))
		end
	end

	return ui.with_header(header, ui.style(ui.stack(sections), { spacing = "normal" }))
end

return table.freeze({ render = render })
