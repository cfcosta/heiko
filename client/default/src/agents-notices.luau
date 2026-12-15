--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function trim(input: string): string
	return (string.gsub(input, "^%s*(.-)%s*$", "%1"))
end

local function answer_slot(agent: string, notice_id: string): string
	return "native/agent-notice-answer/" .. agent .. "/" .. notice_id
end

local function render_notice_controls(
	row: heiko.AgentsNoticeRow,
	compact: boolean,
	children: heiko.RootChildren
): { heiko.Piece }
	local controls: { heiko.Piece } = {}

	if row.kind == "note" then
		if row.pending then
			table.insert(
				controls,
				ui.style(ui.text("Dismissing..."), { text = "caption", tone = "info" })
			)
		else
			table.insert(
				controls,
				ui.button(
					"Dismiss",
					{
						kind = "agents_notices_dismiss",
						agent = row.agent,
						notice_id = row.notice_id,
					},
					"agent-notice-dismiss-" .. row.agent .. "-" .. row.notice_id
				)
			)
		end
		return controls
	end

	if row.kind == "choices" then
		if row.pending then
			table.insert(
				controls,
				ui.style(ui.text("Sending answer..."), { text = "caption", tone = "info" })
			)
			return controls
		end
		local buttons: { heiko.Piece } = {}
		for idx, choice in row.choices do
			local btn = ui.button(
				choice,
				{
					kind = "agents_notices_answer",
					agent = row.agent,
					notice_id = row.notice_id,
					answer = choice,
				},
				"agent-notice-choice-" .. row.agent .. "-" .. row.notice_id .. "-" .. choice
			)
			if idx == 1 then
				btn = ui.style(btn, { tone = "info" })
			end
			table.insert(buttons, btn)
		end
		if #buttons > 0 then
			local group = if compact then ui.stack(buttons) else ui.row(buttons)
			table.insert(controls, ui.style(group, { spacing = "small" }))
		end
		return controls
	end

	-- Free-text question: mount trusted native input slot keyed by (agent, notice_id).
	local slot = children[answer_slot(row.agent, row.notice_id)]
	local field_row: { heiko.Piece } = {}
	if slot then
		table.insert(field_row, slot)
	elseif type(row.draft) == "string" and #row.draft > 0 then
		table.insert(field_row, ui.style(ui.text(row.draft), { text = "caption" }))
	end

	if row.pending then
		table.insert(
			field_row,
			ui.style(ui.text("Sending answer..."), { text = "caption", tone = "info" })
		)
	elseif type(row.draft) == "string" and trim(row.draft) ~= "" then
		table.insert(
			field_row,
			ui.style(
				ui.button(
					"Answer",
					{
						kind = "agents_notices_answer",
						agent = row.agent,
						notice_id = row.notice_id,
						answer = row.draft,
					},
					"agent-notice-answer-" .. row.agent .. "-" .. row.notice_id
				),
				{ tone = "info" }
			)
		)
	end

	if #field_row > 0 then
		local group = if compact then ui.stack(field_row) else ui.row(field_row)
		table.insert(controls, ui.style(group, { spacing = "small" }))
	end
	return controls
end

local function render_notice(
	row: heiko.AgentsNoticeRow,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local kind_label = if row.kind == "note" then "says" else "asks"
	local kind_tone: "neutral" | "info" = if row.kind == "note" then "neutral" else "info"

	local head = ui.style(
		ui.row({
			ui.style(ui.text(row.agent), { text = "body", tone = kind_tone }),
			ui.badge(kind_label, row.kind ~= "note"),
		}),
		{ spacing = "small" }
	)

	local body_items: { heiko.Piece } = {
		head,
		ui.text(row.text),
	}

	if type(row.error) == "string" and #row.error > 0 then
		table.insert(
			body_items,
			ui.style(ui.text(row.error), { text = "caption", tone = "bad" })
		)
	end

	local controls = render_notice_controls(row, compact, children)
	if compact then
		for _, control in controls do
			table.insert(body_items, control)
		end
		return ui.style(ui.stack(body_items), { spacing = "small" })
	end

	local right = ui.style(ui.stack(controls), { spacing = "small" })
	return ui.style(
		ui.row({
			ui.style(ui.stack(body_items), { spacing = "none" }),
			right,
		}),
		{ spacing = "normal" }
	)
end

local function render(
	view: heiko.AgentsNotices,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local data: any = if window ~= nil and (window :: any).state ~= nil and (window :: any).state.agents_notices ~= nil
		then (window :: any).state.agents_notices
		else view
	if #data.notices == 0 then
		return ui.stack({})
	end

	local compact = window.viewport.width < 720
	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Needs you"), { text = "heading" }),
	}
	if data.waiting_count > 0 then
		table.insert(header_items, ui.badge(tostring(data.waiting_count), true))
	end

	local sections: { heiko.Piece } = {
		ui.style(ui.row(header_items), { spacing = "small" }),
	}
	for _, row in data.notices do
		table.insert(sections, render_notice(row, compact, children))
	end

	return ui.style(ui.stack(sections), { spacing = "small" })
end

return table.freeze({ render = render })
