--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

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

local function agent_mark(status: string): string
	if status == "working" or status == "running" then
		return "working"
	elseif status == "at_cap" or status == "broken" or status == "failed" then
		return "failed"
	elseif status == "paused" then
		return "paused"
	elseif status == "done" or status == "ready" then
		return "done"
	end
	return "idle"
end

local function render_wakes(wakes: { heiko.AgentsOverviewWake }): heiko.Piece
	if #wakes == 0 then
		return ui.style(ui.text("—"), { text = "caption", grow = true })
	end
	local items: { heiko.Piece } = {}
	for _, wake in wakes do
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.style(ui.text(wake.kind), { text = "mono", tone = if wake.error then "bad" else "info" }),
					ui.style(ui.text(wake.label), { text = "caption", tone = if wake.error then "bad" else "neutral" }),
				}),
				{ spacing = "small", align = "center" }
			)
		)
	end
	return ui.style(ui.stack(items), { spacing = "none", grow = true })
end

local function render_actions(
	row: heiko.AgentsOverviewRow
): { heiko.Piece }
	local actions: { heiko.Piece } = {}
	if row.can_allow_more then
		table.insert(
			actions,
			ui.style(
				ui.button(
					"Allow as much again today",
					{ kind = "agents_overview_allow_more", id = row.id },
					"agent-allow-" .. row.id
				),
				{ variant = "primary" }
			)
		)
	end
	if kit.non_empty(row.project_id) ~= nil then
		table.insert(
			actions,
			ui.style(
				ui.button("Project", { kind = "agents_overview_open_project", id = row.id }, "agent-project-" .. row.id),
				{ variant = "ghost" }
			)
		)
	end
	if row.has_chat then
		table.insert(
			actions,
			ui.style(
				ui.button("Open", { kind = "agents_overview_open_chat", id = row.id }, "agent-chat-" .. row.id),
				{ variant = "ghost", accessible_name = "Open " .. row.name }
			)
		)
	else
		table.insert(actions, kit.caption("No chat yet", "neutral"))
	end
	return actions
end

local function render_allowance(row: heiko.AgentsOverviewRow, grow: boolean): heiko.Piece
	local total_bars = if type(row.allowance_total) == "number" and row.allowance_total > 0
		then row.allowance_total
		else 16
	local lit_bars = if type(row.allowance_lit) == "number" then row.allowance_lit else 0
	local style: heiko.Style = {
		text = "caption",
		tone = if row.allowance_hot then "bad" else "neutral",
		meter = string.format("%d/%d", lit_bars, total_bars),
	}
	if grow then
		style.grow = true
	end
	return ui.style(ui.text(row.allowance_percent), style)
end

local function render_row(
	row: heiko.AgentsOverviewRow,
	compact: boolean
): heiko.Piece
	local agent_lines: { heiko.Piece } = {
		ui.style(ui.text(row.name), { text = "body", mark = agent_mark(row.status) }),
	}
	local row_caption = kit.non_empty(row.caption)
	if row_caption then
		table.insert(agent_lines, kit.caption(row_caption))
	end
	local warning = kit.non_empty(row.sandbox_warning)
	if warning then
		table.insert(agent_lines, kit.caption(warning, "warn"))
	end

	local purpose_text = if row.purpose ~= "" then row.purpose else "—"
	local last_text = kit.non_empty(row.last_line) or "Nothing yet"
	local actions = render_actions(row)

	if compact then
		local items: { heiko.Piece } = {
			kit.between({
				ui.style(ui.stack(agent_lines), { spacing = "none" }),
				render_allowance(row, true),
			}, "small", "center"),
		}
		if row.purpose ~= "" then
			table.insert(items, kit.caption(row.purpose))
		end
		if #row.wakes > 0 then
			-- In a row of its own: the wakes grow, and what grows in a
			-- column has no width.
			table.insert(items, ui.style(ui.row({ render_wakes(row.wakes) }), { spacing = "none" }))
		end
		table.insert(items, kit.caption(last_text))
		table.insert(items, ui.style(ui.row(actions), { spacing = "small", align = "center" }))
		return ui.style(ui.stack(items), { surface = "inset", spacing = "small" })
	end

	return ui.style(
		ui.row({
			ui.style(ui.stack(agent_lines), { spacing = "none", grow = true }),
			ui.style(ui.text(purpose_text), { text = "caption", grow = true }),
			render_wakes(row.wakes),
			ui.style(ui.text(last_text), { text = "caption", grow = true }),
			render_allowance(row, true),
			ui.style(ui.row(actions), { spacing = "small", align = "center" }),
		}),
		{ spacing = "normal", align = "center" }
	)
end

local function table_head(): heiko.Piece
	return ui.style(
		ui.row({
			ui.style(ui.text("Agent"), { text = "caption", grow = true }),
			ui.style(ui.text("What it does"), { text = "caption", grow = true }),
			ui.style(ui.text("Wakes on"), { text = "caption", grow = true }),
			ui.style(ui.text("Last"), { text = "caption", grow = true }),
			ui.style(ui.text("Today"), { text = "caption", grow = true }),
			ui.style(ui.text(""), { text = "caption" }),
		}),
		{ surface = "table_head", spacing = "normal", align = "center" }
	)
end

local function render(
	view: heiko.AgentsOverview,
	window: heiko.Window,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren,
	notices_piece: heiko.Piece?
): heiko.Piece
	local data: any = if window ~= nil and (window :: any).state ~= nil and (window :: any).state.agents_overview ~= nil
		then (window :: any).state.agents_overview
		else view
	local compact = window.viewport.width < 720

	local right_items: { heiko.Piece } = {}
	if data.total > 0 then
		table.insert(right_items, kit.caption(count_label(data.total)))
	end
	if data.waits > 0 then
		table.insert(right_items, ui.badge(waits_label(data.waits), true))
	end
	if data.can_create then
		table.insert(
			right_items,
			ui.style(
				ui.button("New agent", { kind = "agents_overview_new_agent" }, "agents-new"),
				{ variant = "primary" }
			)
		)
	end

	local header: heiko.Piece
	if #right_items == 0 then
		header = kit.heading("Agents")
	elseif compact then
		header = ui.style(
			ui.stack({
				kit.heading("Agents"),
				ui.style(ui.row(right_items), { spacing = "small", align = "center" }),
			}),
			{ spacing = "small" }
		)
	else
		header = ui.style(
			ui.row({
				kit.heading("Agents"),
				ui.style(ui.row(right_items), { spacing = "normal", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "normal" }
		)
	end

	local sections: { heiko.Piece } = {}
	if notices_piece then
		table.insert(sections, notices_piece)
		table.insert(sections, kit.caption("Every agent", "neutral"))
	end

	if #data.rows == 0 then
		table.insert(sections, ui.style(ui.text("No agents yet."), { tone = "neutral" }))
	else
		local table_rows: { heiko.Piece } = {}
		if not compact then
			table.insert(table_rows, table_head())
		end
		for _, row in data.rows do
			table.insert(table_rows, render_row(row, compact))
		end
		table.insert(sections, ui.style(ui.stack(table_rows), { spacing = "small" }))
	end

	return ui.with_header(header, kit.stack(sections, "normal"))
end

return table.freeze({ render = render })
