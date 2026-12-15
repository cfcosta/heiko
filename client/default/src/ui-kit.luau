--!strict

local heiko = require("heiko")
local ui = heiko.ui

export type Tone = "neutral" | "good" | "warn" | "bad" | "info"
export type Spacing = "none" | "small" | "normal" | "large"
export type Align = "start" | "center" | "end"
export type Surface = "none" | "card" | "panel" | "inset" | "segmented" | "drop_zone" | "table_head"
export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "chip" | "tab" | "segment" | "pill" | "check"

export type PageHeaderOptions = {
	title: string,
	title_text: ("heading" | "title")?,
	breadcrumbs: { heiko.Piece }?,
	badges: { heiko.Piece }?,
	actions: { heiko.Piece }?,
	subtitle: heiko.Piece?,
	error: any,
	compact: boolean?,
}

export type ConfirmRowOptions = {
	prompt: string?,
	prompt_tone: Tone?,
	confirm_label: string,
	on_confirm: heiko.Action,
	confirm_key: string?,
	confirm_variant: ButtonVariant?,
	cancel_label: string?,
	on_cancel: heiko.Action,
	cancel_key: string?,
	cancel_variant: ButtonVariant?,
}

export type VirtualListOptions<T> = {
	key: string,
	count: number,
	revision: string,
	row_height: number?,
	start: number,
	rows: any,
	anchor_index: number?,
	locate: ((string) -> number?)?,
	viewport: heiko.VirtualViewport?,
	empty: (string | heiko.Piece)?,
	render_row: (T, number) -> heiko.VirtualRow?,
}

local function non_empty(value: any): string?
	if type(value) == "string" and #value > 0 then
		return value
	end
	return nil
end

local function truncate(raw: string, max_chars: number): string
	local len = utf8.len(raw)
	if len == nil or len <= max_chars then
		return raw
	end
	local cutoff = utf8.offset(raw, math.max(1, max_chars))
	if cutoff == nil then
		return raw
	end
	return string.sub(raw, 1, cutoff - 1) .. "…"
end

local function heading(text: string, tone: Tone?): heiko.Piece
	if tone ~= nil then
		return ui.style(ui.text(text), { text = "heading", tone = tone })
	end
	return ui.style(ui.text(text), { text = "heading" })
end

local function title(text: string, tone: Tone?): heiko.Piece
	if tone ~= nil then
		return ui.style(ui.text(text), { text = "title", tone = tone })
	end
	return ui.style(ui.text(text), { text = "title" })
end

local function body(text: string, tone: Tone?): heiko.Piece
	if tone ~= nil then
		return ui.style(ui.text(text), { text = "body", tone = tone })
	end
	return ui.style(ui.text(text), { text = "body" })
end

local function caption(text: string, tone: Tone?): heiko.Piece
	if tone ~= nil then
		return ui.style(ui.text(text), { text = "caption", tone = tone })
	end
	return ui.style(ui.text(text), { text = "caption" })
end

local function mono(text: string, tone: Tone?): heiko.Piece
	if tone ~= nil then
		return ui.style(ui.text(text), { text = "mono", tone = tone })
	end
	return ui.style(ui.text(text), { text = "mono" })
end

local function error_banner(message: any): heiko.Piece?
	local msg = non_empty(message)
	if msg == nil then
		return nil
	end
	return caption(msg, "bad")
end

local function empty_state(message: string): heiko.Piece
	return caption(message)
end

local function status_tone(status: string): Tone
	if status == "working" or status == "running" or status == "in_progress" then
		return "info"
	elseif status == "paused" or status == "at_cap" or status == "waiting" or status == "pending" then
		return "warn"
	elseif status == "broken" or status == "failed" or status == "error" then
		return "bad"
	elseif status == "ready" or status == "done" or status == "active" or status == "connected" then
		return "good"
	end
	return "neutral"
end

local function row(items: { heiko.Piece }, spacing: Spacing?, align: Align?): heiko.Piece
	local style: heiko.Style = {}
	if spacing ~= nil then
		style.spacing = spacing
	end
	if align ~= nil then
		style.align = align
	end
	return ui.style(ui.row(items), style)
end

local function stack(items: { heiko.Piece }, spacing: Spacing?): heiko.Piece
	if spacing ~= nil then
		return ui.style(ui.stack(items), { spacing = spacing })
	end
	return ui.stack(items)
end

local function between(items: { heiko.Piece }, spacing: Spacing?, align: Align?): heiko.Piece
	local style: heiko.Style = {
		justify = "between",
		spacing = spacing or "normal",
	}
	if align ~= nil then
		style.align = align
	end
	return ui.style(ui.row(items), style)
end

local function card(items: { heiko.Piece }, spacing: Spacing?): heiko.Piece
	if spacing ~= nil then
		return ui.style(ui.stack(items), { surface = "card", spacing = spacing })
	end
	return ui.style(ui.stack(items), { surface = "card" })
end

local function button(label: string, action: heiko.Action, key: string?, variant: ButtonVariant?): heiko.Piece
	local btn = ui.button(label, action, key)
	if variant ~= nil then
		return ui.style(btn, { variant = variant })
	end
	return btn
end

local function action_row(items: { heiko.Piece }, spacing: Spacing?): heiko.Piece
	return ui.style(ui.row(items), { spacing = spacing or "small", align = "center" })
end

local function chunk_rows(items: { heiko.Piece }, per_row: number, spacing: Spacing?): { heiko.Piece }
	local rows: { heiko.Piece } = {}
	local line: { heiko.Piece } = {}
	local limit = math.max(1, per_row)
	local gap: Spacing = spacing or "small"
	for _, item in items do
		table.insert(line, item)
		if #line == limit then
			table.insert(rows, ui.style(ui.row(line), { spacing = gap }))
			line = {}
		end
	end
	if #line > 0 then
		table.insert(rows, ui.style(ui.row(line), { spacing = gap }))
	end
	return rows
end

local function confirm_row(opts: ConfirmRowOptions): heiko.Piece
	local buttons = action_row({
		button(opts.confirm_label, opts.on_confirm, opts.confirm_key, opts.confirm_variant),
		button(opts.cancel_label or "Cancel", opts.on_cancel, opts.cancel_key, opts.cancel_variant),
	})
	local prompt = non_empty(opts.prompt)
	if prompt ~= nil then
		return stack({
			if opts.prompt_tone ~= nil
				then ui.style(ui.text(prompt), { tone = opts.prompt_tone })
				else ui.text(prompt),
			buttons,
		}, "small")
	end
	return buttons
end

local function page_header(opts: PageHeaderOptions): heiko.Piece
	local title_piece = if opts.title_text == "title"
		then title(opts.title)
		else heading(opts.title)
	local title_group: heiko.Piece = title_piece
	if opts.badges ~= nil and #opts.badges > 0 then
		local parts: { heiko.Piece } = { title_piece }
		for _, badge in opts.badges do
			table.insert(parts, badge)
		end
		title_group = action_row(parts)
	end

	local top: heiko.Piece = title_group
	if opts.actions ~= nil and #opts.actions > 0 then
		local actions_piece = if #opts.actions == 1
			then opts.actions[1]
			else action_row(opts.actions)
		if opts.compact then
			top = stack({ title_group, actions_piece }, "small")
		else
			top = between({ title_group, actions_piece }, "normal", "center")
		end
	end

	local lines: { heiko.Piece } = {}
	if opts.breadcrumbs ~= nil and #opts.breadcrumbs > 0 then
		table.insert(lines, action_row(opts.breadcrumbs))
	end
	table.insert(lines, top)
	if opts.subtitle ~= nil then
		table.insert(lines, opts.subtitle)
	end
	local err = error_banner(opts.error)
	if err ~= nil then
		table.insert(lines, err)
	end

	if #lines == 1 then
		return lines[1]
	end
	return stack(lines, "small")
end

local function virtual_list<T>(opts: VirtualListOptions<T>): heiko.Piece
	if opts.count == 0 then
		if type(opts.empty) == "string" then
			return empty_state(opts.empty)
		elseif opts.empty ~= nil then
			return opts.empty :: heiko.Piece
		end
		return ui.text("")
	end
	local source: heiko.VirtualSource = {
		key = opts.key,
		count = opts.count,
		revision = opts.revision,
		row_height = opts.row_height,
		locate = opts.locate or function(_: string)
			return opts.anchor_index
		end,
		read_rows = function(start: number, length: number)
			local rows: { heiko.VirtualRow } = {}
			for index = start, start + length - 1 do
				local item = opts.rows[index - opts.start + 1]
				if item ~= nil then
					local rendered = opts.render_row(item, index)
					if rendered ~= nil then
						table.insert(rows, rendered)
					end
				end
			end
			return { revision = opts.revision, rows = rows }
		end,
	}
	return ui.virtual_list(source, opts.viewport)
end

return table.freeze({
	non_empty = non_empty,
	truncate = truncate,
	heading = heading,
	title = title,
	body = body,
	caption = caption,
	mono = mono,
	error_banner = error_banner,
	empty_state = empty_state,
	status_tone = status_tone,
	row = row,
	stack = stack,
	between = between,
	card = card,
	button = button,
	action_row = action_row,
	chunk_rows = chunk_rows,
	confirm_row = confirm_row,
	page_header = page_header,
	virtual_list = virtual_list,
})
