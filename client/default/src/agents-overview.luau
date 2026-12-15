--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local NEEDS_YOU_SLOT = "native/agents-needs-you"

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
		table.insert(items, kit.caption(line, if wake.error then "bad" else "info"))
	end
	return items
end

local function render_actions(
	row: heiko.AgentsOverviewRow
): { heiko.Piece }
	local actions: { heiko.Piece } = {}
	if row.has_chat then
		table.insert(
			actions,
			ui.button("Open chat", { kind = "agents_overview_open_chat", id = row.id }, "agent-chat-" .. row.id)
		)
	else
		table.insert(actions, kit.caption("No chat yet", "neutral"))
	end
	if kit.non_empty(row.project_id) ~= nil then
		table.insert(
			actions,
			ui.button("Project", { kind = "agents_overview_open_project", id = row.id }, "agent-project-" .. row.id)
		)
	end
	if row.can_allow_more then
		table.insert(
			actions,
			ui.button("Allow as much again today", { kind = "agents_overview_allow_more", id = row.id }, "agent-allow-" .. row.id)
		)
	end
	return actions
end

local function render_row(
	row: heiko.AgentsOverviewRow,
	compact: boolean
): heiko.Piece
	local tone = kit.status_tone(row.status)
	local head_items: { heiko.Piece } = {
		kit.body(row.name, tone),
		ui.badge(row.status_label, row.allowance_hot),
	}
	local row_caption = kit.non_empty(row.caption)
	if row_caption then
		table.insert(head_items, kit.caption(row_caption))
	end
	local head = kit.row(head_items, "small")

	local details: { heiko.Piece } = { head }
	if row.purpose ~= "" then
		table.insert(details, kit.caption(row.purpose))
	end
	local warning = kit.non_empty(row.sandbox_warning)
	if warning then
		table.insert(details, kit.caption(warning, "warn"))
	end
	for _, wake_piece in render_wakes(row.wakes) do
		table.insert(details, wake_piece)
	end

	local last_text = kit.non_empty(row.last_line) or "Nothing yet"
	local allowance_text = string.format("%s of today's allowance", row.allowance_percent)
	local meta = kit.stack({
		kit.caption(last_text),
		kit.caption(allowance_text, if row.allowance_hot then "warn" else "neutral"),
	}, "none")

	local actions = render_actions(row)
	if compact then
		return kit.stack({
			kit.stack(details, "none"),
			meta,
			kit.stack(actions, "small"),
		}, "small")
	end

	return kit.row({
		kit.stack(details, "none"),
		meta,
		kit.row(actions, "small"),
	}, "normal")
end

local function render(
	view: heiko.AgentsOverview,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren,
	notices_piece: heiko.Piece?
): heiko.Piece
	local data: any = if window ~= nil and (window :: any).state ~= nil and (window :: any).state.agents_overview ~= nil
		then (window :: any).state.agents_overview
		else view
	local compact = window.viewport.width < 720

	local header_items: { heiko.Piece } = { kit.heading("Agents") }
	if data.total > 0 then
		table.insert(header_items, kit.caption(count_label(data.total)))
	end
	if data.waits > 0 then
		table.insert(header_items, ui.badge(waits_label(data.waits), true))
	end
	if data.can_create then
		table.insert(
			header_items,
			ui.button("New agent", { kind = "agents_overview_new_agent" }, "agents-new")
		)
	end
	local header = if compact
		then kit.stack(header_items, "small")
		else kit.row(header_items, "normal")

	local sections: { heiko.Piece } = {}
	local needs_you: heiko.Piece? = notices_piece
	if needs_you == nil and data.has_needs_you then
		needs_you = children[NEEDS_YOU_SLOT]
	end
	if needs_you then
		table.insert(sections, needs_you)
		table.insert(sections, kit.caption("Every agent", "neutral"))
	end

	if #data.rows == 0 then
		table.insert(sections, ui.style(ui.text("No agents yet."), { tone = "neutral" }))
	else
		for _, row in data.rows do
			table.insert(sections, render_row(row, compact))
		end
	end

	return ui.with_header(header, kit.stack(sections, "normal"))
end

return table.freeze({ render = render })
