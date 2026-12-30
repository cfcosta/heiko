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
	if row.allowance.extend then
		table.insert(
			actions,
			ui.style(
				ui.button(
					"Allow as much again today",
					{ kind = "agents_allow_more", agent = row.id, expected = row.allowance.extend },
					"agent-allow-" .. row.id
				),
				{ variant = "primary" }
			)
		)
	end
	table.insert(
		actions,
		ui.style(
			ui.button("Settings", { kind = "agents_overview_open_settings", id = row.id }, "agent-settings-" .. row.id),
			{ variant = "ghost" }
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
	local style: heiko.Style = {
		text = "caption",
		tone = if row.status == "at_cap" then "bad" else "neutral",
		meter = string.format("%d/%d", row.allowance.lit, row.allowance.total),
		grow = true,
	}
	return ui.style(ui.text(row.allowance.percent), style)
end

local function render_row(row: Row, compact: boolean): heiko.Piece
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
		table.insert(items, ui.style(ui.row(actions), { spacing = "small", align = "center" }))
		return ui.style(ui.stack(items), { surface = "inset", spacing = "small" })
	end

	return ui.style(
		ui.row({
			ui.style(ui.stack(agent_lines), { spacing = "none", grow = true }),
			ui.style(ui.text(purpose_text), { text = "caption", grow = true }),
			render_wakes(row.wakes),
			ui.style(ui.text(last_text), { text = "caption", grow = true }),
			render_allowance(row),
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
			ui.style(ui.text("Triggers"), { text = "caption", grow = true }),
			ui.style(ui.text("Last"), { text = "caption", grow = true }),
			ui.style(ui.text("Today"), { text = "caption", grow = true }),
			kit.caption(""),
		}),
		{ surface = "table_head", spacing = "normal", align = "center" }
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
		ui.style(ui.button("New agent", { kind = "agents_overview_new_agent" }, "agents-new"), { variant = "primary" })
	)

	local header: heiko.Piece
	if compact then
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
		table.insert(sections, kit.card({
			kit.heading("No agents yet."),
			kit.body("Give your first agent a name and a role. Ask it to build an app, plan a routine or take on a task."),
			kit.caption("Each agent has a private workspace. Agents can send each other messages and assign work through issues."),
		}, { max_width = 560 }))
	else
		local table_rows: { heiko.Piece } = {}
		if not compact then
			table.insert(table_rows, table_head())
		end
		for _, row in data.rows do
			table.insert(table_rows, render_row(row, compact))
		end
		table.insert(sections, kit.stack(table_rows, "small"))
	end

	return ui.with_header(header, kit.stack(sections, "normal"))
end

return table.freeze({ render = render })
