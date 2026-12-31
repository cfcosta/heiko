--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

export type Status = "working" | "waiting" | "paused" | "at_cap" | "broken"
export type AllowanceMeter = {
	extend: { daily_cap: number, grant: { since: number, tokens: number } }?,
	percent: string,
	lit: number,
	total: number,
}

type Wake = { kind: string, label: string, error: boolean }
type Row = {
	id: string,
	name: string,
	purpose: string,
	status: Status,
	caption: string?,
	sandbox_warning: string?,
	wakes: { Wake },
	last_line: string?,
	allowance: AllowanceMeter,
	has_chat: boolean,
}
export type View = { waits: number, rows: { Row } }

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

local function agent_mark(status: Status): string
	if status == "working" then
		return "working"
	elseif status == "at_cap" or status == "broken" then
		return "failed"
	elseif status == "paused" then
		return "paused"
	end
	return "idle"
end

local function break_identifier(token: string): string
	if #token <= 20 then
		return token
	end
	if string.find(token, "__", 1, true) ~= nil then
		local parts = string.split(token, "__")
		local lines: { string } = {}
		local current = ""
		for i, part in parts do
			local piece = if i < #parts then part .. "__" else part
			if #current > 0 and #current + #piece > 20 then
				table.insert(lines, current)
				current = piece
			else
				current ..= piece
			end
		end
		if #current > 0 then
			table.insert(lines, current)
		end
		return table.concat(lines, "\n")
	end
	if string.find(token, "_", 1, true) ~= nil then
		local parts = string.split(token, "_")
		local lines: { string } = {}
		local current = ""
		for i, part in parts do
			local piece = if i < #parts then part .. "_" else part
			if #current > 0 and #current + #piece > 20 then
				table.insert(lines, current)
				current = piece
			else
				current ..= piece
			end
		end
		if #current > 0 then
			table.insert(lines, current)
		end
		return table.concat(lines, "\n")
	end
	return token
end

local function format_wake_label(label: string): (string, string?)
	local every_pos = string.find(label, " every ", 1, true)
	local body = label
	local cadence: string? = nil
	if every_pos ~= nil then
		body = string.sub(label, 1, every_pos - 1)
		cadence = string.sub(label, every_pos + 1)
	end
	local words = string.split(body, " ")
	for i, word in words do
		words[i] = break_identifier(word)
	end
	return table.concat(words, " "), cadence
end

local function render_wakes(wakes: { Wake }): heiko.Piece
	if #wakes == 0 then
		return ui.style(ui.text("—"), { text = "caption", grow = true })
	end
	local items: { heiko.Piece } = {}
	for _, wake in wakes do
		local body, cadence = format_wake_label(wake.label)
		local tone: kit.Tone = if wake.error then "bad" else "neutral"
		local head_pieces: { heiko.Piece } = {
			kit.mono(wake.kind, if wake.error then "bad" else "info"),
		}
		if cadence ~= nil then
			table.insert(head_pieces, kit.caption(cadence, tone))
		end
		table.insert(
			items,
			kit.stack({
				ui.style(ui.row(head_pieces), { spacing = "small", align = "center" }),
				kit.caption(body, tone),
			}, "none")
		)
	end
	return ui.style(ui.stack(items), { spacing = "small", grow = true })
end

local function render_actions(row: Row): { heiko.Piece }
	local actions: { heiko.Piece } = {}
	table.insert(
		actions,
		kit.button(
			"Settings",
			kit.dispatch({ kind = "agents_overview_open_settings", id = row.id }),
			"agent-settings-" .. row.id,
			"ghost"
		)
	)
	local label = if row.has_chat then "Open" else "Start chat"
	table.insert(
		actions,
		ui.style(
			ui.button(label, { kind = "agents_overview_open_chat", id = row.id }, "agent-chat-" .. row.id),
			{ variant = "ghost", accessible_name = label .. " " .. row.name }
		)
	)
	return actions
end

local function render_allowance(row: Row): heiko.Piece
	local fraction = if row.allowance.total > 0 then row.allowance.lit / row.allowance.total else 0
	local today = kit.bars(row.allowance.percent, fraction, {
		tone = if row.status == "at_cap" then "bad" else "neutral",
		grow = true,
	})
	if not row.allowance.extend then
		return today
	end
	return ui.style(
		ui.stack({
			kit.row({ today }, "none"),
			kit.button(
				"Allow as much again today",
				kit.dispatch({ kind = "agents_allow_more", agent = row.id, expected = row.allowance.extend }),
				"agent-allow-" .. row.id,
				"primary"
			),
		}),
		{ spacing = "small", grow = true }
	)
end

local function build_agent_lines(row: Row): { heiko.Piece }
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
	return agent_lines
end

local function render_compact_row(row: Row): heiko.Piece
	local agent_lines = build_agent_lines(row)
	local last_text = kit.non_empty(row.last_line) or "Nothing yet"
	local actions = render_actions(row)

	local items: { heiko.Piece } = {
		kit.between({
			kit.stack(agent_lines, "none"),
			render_allowance(row),
		}, "small", "center"),
	}
	if row.purpose ~= "" then
		table.insert(items, kit.caption(row.purpose))
	end
	if #row.wakes > 0 then
		-- In a row of its own: the wakes grow, and what grows in a
		-- column has no width.
		table.insert(items, kit.row({ render_wakes(row.wakes) }, "none"))
	end
	table.insert(items, kit.caption(last_text))
	table.insert(items, kit.action_row(actions))
	return ui.style(ui.stack(items), { surface = "inset", spacing = "small" })
end

-- The heading and every row give the buttons the same width, so the other
-- columns stand under their headings.
local function actions_cell(actions: { heiko.Piece }): heiko.Piece
	return ui.style(ui.row(actions), { spacing = "small", align = "center", justify = "end", grow = true })
end

local function render_desktop_row(row: Row): heiko.Piece
	local agent_lines = build_agent_lines(row)
	local purpose_text = if row.purpose ~= "" then row.purpose else "—"
	local last_text = kit.non_empty(row.last_line) or "Nothing yet"
	return kit.surface(
		kit.row({
			kit.grow(kit.stack(agent_lines, "none")),
			kit.grow(kit.caption(purpose_text)),
			render_wakes(row.wakes),
			kit.grow(kit.caption(last_text)),
			render_allowance(row),
			actions_cell(render_actions(row)),
		}, "large", "center"),
		"table_row"
	)
end

local function table_head(): heiko.Piece
	return kit.surface(
		kit.row({
			kit.grow(kit.caption("Agent")),
			kit.grow(kit.caption("What it does")),
			kit.grow(kit.caption("Triggers")),
			kit.grow(kit.caption("Last")),
			kit.grow(kit.caption("Today")),
			actions_cell({}),
		}, "large", "center"),
		"table_head"
	)
end

local function render(
	data: View,
	window: heiko.Window,
	_nav: heiko.Navigation,
	_children: heiko.RootChildren,
	notices_piece: heiko.Piece?
): heiko.Piece
	local compact = window.viewport.width < 720

	local right_items: { heiko.Piece } = {}
	if #data.rows > 0 then
		table.insert(right_items, kit.caption(count_label(#data.rows)))
	end
	if data.waits > 0 then
		table.insert(right_items, ui.badge(waits_label(data.waits), true))
	end
	table.insert(
		right_items,
		kit.button("New agent", kit.dispatch({ kind = "agents_overview_new_agent" }), "agents-new", "primary")
	)

	local header = kit.page_header({
		title = "Agents",
		actions = right_items,
		compact = compact,
	})

	local sections: { heiko.Piece } = {}
	if notices_piece then
		table.insert(sections, notices_piece)
		table.insert(sections, kit.caption("Every agent", "neutral"))
	end

	if #data.rows == 0 then
		table.insert(sections, kit.card({
			kit.heading("No agents yet."),
			kit.body("Give your first agent a name and a role. Ask it to build an app, plan a routine or take on a task."),
			kit.caption("Each agent has a private workspace. Agents can send each other messages and assign work through issues."),
		}, { max_width = 560 }))
	elseif compact then
		local compact_rows: { heiko.Piece } = {}
		for _, row in data.rows do
			table.insert(compact_rows, render_compact_row(row))
		end
		table.insert(sections, kit.stack(compact_rows, "small"))
	else
		local table_rows: { heiko.Piece } = { table_head() }
		for _, row in data.rows do
			table.insert(table_rows, render_desktop_row(row))
		end
		table.insert(sections, kit.stack(table_rows, "none"))
	end

	return ui.with_header(header, kit.stack(sections, "normal"))
end

return table.freeze({ render = render })
