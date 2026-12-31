--!strict

local heiko = require("@heiko")
local ui = heiko.ui

export type Tone = "neutral" | "good" | "warn" | "bad" | "info"
-- Session marks come from RunDisplay::word in heiko-ui-state.
export type RunWord = "working" | "done" | "failed" | "stopped"
export type Spacing = "none" | "small" | "normal" | "large"
export type Align = "start" | "center" | "end"
export type Surface = "none" | "card" | "panel" | "inset" | "segmented" | "drop_zone" | "table_head" | "table_row"
export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "chip" | "tab" | "segment" | "pill" | "check"

export type DispatchPayload = {
	kind: string,
	[string]: unknown,
}

export type CallCard = {
	call_id: string,
}

export type PageHeaderOptions = {
	title: string,
	title_text: ("heading" | "title")?,
	breadcrumbs: { heiko.Piece }?,
	badges: { heiko.Piece }?,
	actions: { heiko.Piece }?,
	subtitle: heiko.Piece?,
	error: string?,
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
	rows: { read [number]: T },
	id: (T) -> string,
	anchor_index: number?,
	viewport: heiko.VirtualViewport?,
	empty: (string | heiko.Piece)?,
	render_row: (T, number) -> heiko.Piece,
}

export type CardOptions = {
	spacing: Spacing?,
	surface: Surface?,
	align: Align?,
	max_width: number?,
	grow: boolean?,
	reveal: string?,
}

export type TableOptions = {
	-- By row number: the row the person was led to.
	reveals: { [number]: string }?,
	-- What stands around the row with this number.
	around: ((row: number, line: heiko.Piece) -> heiko.Piece)?,
	spacing: Spacing?,
	row_spacing: Spacing?,
	empty: string?,
	empty_tone: Tone?,
	surface: Surface?,
}

export type EmptyOptions = {
	surface: Surface?,
	align: Align?,
	tone: Tone?,
	max_width: number?,
}

export type AlertOptions = {
	title: string?,
	tone: Tone?,
	surface: Surface?,
	spacing: Spacing?,
}

export type MetricOptions = {
	delta: string?,
	tone: Tone?,
	surface: Surface?,
	spacing: Spacing?,
	grow: boolean?,
}

export type DetailItem = {
	label: string,
	value: string | heiko.Piece,
}

export type DetailsOptions = {
	compact: boolean?,
	spacing: Spacing?,
}

export type SectionOptions = {
	subtitle: (string | heiko.Piece)?,
	actions: { heiko.Piece }?,
	spacing: Spacing?,
	surface: Surface?,
}

export type TabItem = {
	id: string,
	label: string,
	badge: string?,
	disabled: boolean?,
	key: string?,
}

export type BarsOptions = {
	value: string?,
	tone: Tone?,
	grow: boolean?,
}

export type ChoiceOption = {
	id: string,
	label: string,
	disabled: boolean?,
}

export type FieldOptions = {
	key: string?,
	hint: string?,
	error: string?,
	input: heiko.Piece?,
}

export type SettingRowOptions = {
	title: string,
	description: string?,
	control: heiko.Piece,
	compact: boolean?,
	heading: boolean?,
	surface: Surface?,
}

export type SelectOption = {
	key: string?,
	label: string,
	detail: string?,
	selected: boolean?,
	action: heiko.Action,
}

export type SelectOptions = {
	title: string,
	description: string?,
	current_label: string,
	open: boolean,
	toggle_action: heiko.Action,
	key: string,
	options: { SelectOption },
	compact: boolean?,
	heading: boolean?,
	surface: Surface?,
	accessible_name: string?,
}

local function non_empty(value: unknown): string?
	if type(value) == "string" and #value > 0 then
		return value
	end
	return nil
end

local function dispatch(payload: DispatchPayload): heiko.Action
	return (payload :: unknown) :: heiko.Action
end

local function find_card<C>(cards: { read [number]: C & CallCard }?, call_id: string): C?
	if not cards then return nil end
	for _, card in cards do
		if card.call_id == call_id then
			return card
		end
	end
	return nil
end

-- The letter a changed file's kind shows as: `A`dded, `D`eleted (removed)
-- or `M`odified.
local function change_kind_letter(kind: string): string
	if kind == "added" then
		return "A"
	elseif kind == "removed" then
		return "D"
	else
		return "M"
	end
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

local function display_title(text: string, _compact: boolean?, tone: Tone?): heiko.Piece
	return title(text, tone)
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

local function error_banner(message: unknown): heiko.Piece?
	local msg = non_empty(message)
	if msg == nil then
		return nil
	end
	return caption(msg, "bad")
end

local function empty_state(message: string): heiko.Piece
	return caption(message)
end

local RUN_WORDS: { [RunWord]: { label: string, tone: Tone } } = {
	working = { label = "Working", tone = "info" },
	done = { label = "Done", tone = "good" },
	failed = { label = "Failed", tone = "bad" },
	stopped = { label = "Stopped", tone = "neutral" },
}

local function run_label(word: RunWord): string
	return RUN_WORDS[word].label
end

local function run_tone(word: RunWord): Tone
	return RUN_WORDS[word].tone
end

local STATUS_TONES: { [string]: Tone } = {
	working = "info",
	running = "info",
	ok = "good",
	paused = "warn",
	at_cap = "warn",
	warn = "warn",
	broken = "bad",
	error = "bad",
	danger = "bad",
}

local function status_tone(status: string, fallback: Tone?): Tone
	return STATUS_TONES[status] or fallback or "neutral"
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

-- Let the subject wrap inside the space left by trailing badges and actions.
local function with_trailing(items: { heiko.Piece }, trailing: { heiko.Piece }): heiko.Piece
	if #trailing == 0 then
		return row(items, "small", "center")
	end
	return row({
		ui.style(ui.row(items), { spacing = "small", align = "center", grow = true }),
		row(trailing, "small", "center"),
	}, "small", "center")
end

local function stack(items: { heiko.Piece }, spacing: Spacing?): heiko.Piece
	if spacing ~= nil then
		return ui.style(ui.stack(items), { spacing = spacing })
	end
	return ui.stack(items)
end

local function actions(items: { heiko.Piece }, compact: boolean, max_width: number?): heiko.Piece
	local content = if compact then ui.stack(items) else ui.row(items)
	return ui.style(content, { spacing = "small", max_width = max_width })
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

local function card(items: { heiko.Piece }, opts: (Spacing | CardOptions)?): heiko.Piece
	local style: heiko.Style = { surface = "card" }
	if type(opts) == "string" then
		style.spacing = opts :: Spacing
	elseif type(opts) == "table" then
		local card_opts = opts :: CardOptions
		if card_opts.surface ~= nil then
			style.surface = card_opts.surface
		end
		if card_opts.spacing ~= nil then
			style.spacing = card_opts.spacing
		end
		if card_opts.align ~= nil then
			style.align = card_opts.align
		end
		if card_opts.max_width ~= nil then
			style.max_width = card_opts.max_width
		end
		if card_opts.grow ~= nil then
			style.grow = card_opts.grow
		end
		style.reveal = card_opts.reveal
	end
	return ui.style(ui.stack(items), style)
end

-- The letter on an agent's face.
local function initial(name: string): string
	if #name == 0 then
		return "P"
	end
	local first = utf8.offset(name, 2)
	local letter = if first then string.sub(name, 1, first - 1) else name
	return string.upper(letter)
end

-- What a tool did, on one line. A press on the line opens the rest.
export type ToolLine = {
	tool: string, subject: string?, receipt: string?, bad: boolean?,
	toggle: { label: string, action: heiko.Action, key: string }?,
	actions: { heiko.Piece }?,
}

local function tool_line(line: ToolLine): heiko.Piece
	local said: { heiko.Piece } = {
		ui.style(ui.text(line.tool), { text = "tool", tone = if line.bad then "bad" else nil }),
		ui.style(ui.text(line.subject or ""), { text = "body", grow = true }),
	}
	if line.receipt and line.receipt ~= "" then
		table.insert(said, caption(truncate(line.receipt, 60)))
	end
	local toggle = line.toggle
	local whole = row(said, "normal", "center")
	if toggle then whole = ui.press(whole, ui.button(toggle.label, toggle.action, toggle.key), false) end
	if not line.actions or #line.actions == 0 then return whole end
	local parts = table.clone(line.actions)
	table.insert(parts, 1, ui.style(ui.stack({ whole }), { grow = true }))
	return row(parts, "normal", "center")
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

local function row_id(entry: { read id: string }): string
	return entry.id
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
		locate = function(anchor: string)
			for index, item in opts.rows do
				if opts.id(item) == anchor then return opts.start + index - 1 end
			end
			return opts.anchor_index
		end,
		read_rows = function(start: number, length: number)
			local rows: { heiko.VirtualRow } = {}
			for index = start, start + length - 1 do
				local item = opts.rows[index - opts.start + 1]
				table.insert(rows, { id = opts.id(item), content = opts.render_row(item, index) })
			end
			return { revision = opts.revision, rows = rows }
		end,
	}
	return ui.virtual_list(source, opts.viewport)
end

local function header(title_text: string, subtitle: (string | heiko.Piece)?, actions: { heiko.Piece }?): heiko.Piece
	local subtitle_piece: heiko.Piece? = nil
	if type(subtitle) == "string" then
		local sub = non_empty(subtitle)
		if sub ~= nil then
			subtitle_piece = caption(sub)
		end
	elseif subtitle ~= nil then
		subtitle_piece = subtitle :: heiko.Piece
	end
	return page_header({
		title = title_text,
		subtitle = subtitle_piece,
		actions = actions,
	})
end

local function empty(title_text: string, detail: string?, opts: EmptyOptions?): heiko.Piece
	local detail_text = non_empty(detail)
	local tone = if opts ~= nil then opts.tone else nil
	local items: { heiko.Piece } = if detail_text ~= nil
		then { body(title_text, tone), caption(detail_text, tone) }
		else { caption(title_text, tone) }
	if opts ~= nil and (opts.surface ~= nil or opts.align ~= nil or opts.max_width ~= nil) then
		local style: heiko.Style = {}
		if opts.surface ~= nil then
			style.surface = opts.surface
		end
		if opts.align ~= nil then
			style.align = opts.align
		end
		if opts.max_width ~= nil then
			style.max_width = opts.max_width
		end
		if #items > 1 then
			style.spacing = "small"
		end
		return ui.style(ui.stack(items), style)
	end
	if #items > 1 then
		return stack(items, "small")
	end
	return items[1]
end

local function alert(text: string, opts: AlertOptions?): heiko.Piece
	local tone: Tone = if opts ~= nil and opts.tone ~= nil then opts.tone else "neutral"
	local accent: Tone? = if tone == "neutral" then nil else tone
	local items: { heiko.Piece } = {}
	local heading_text: string? = if opts ~= nil then non_empty(opts.title) else nil
	if heading_text ~= nil then
		table.insert(items, heading(heading_text, accent))
	end
	table.insert(items, body(text, accent))
	return card(items, {
		surface = if opts ~= nil and opts.surface ~= nil then opts.surface else "card",
		spacing = if opts ~= nil and opts.spacing ~= nil then opts.spacing else "small",
	})
end

local function metric(label: string, value: string, opts: MetricOptions?): heiko.Piece
	local tone: Tone = if opts ~= nil and opts.tone ~= nil then opts.tone else "neutral"
	local items: { heiko.Piece } = {
		caption(label, "neutral"),
		ui.style(ui.text(value), { text = "figure" }),
	}
	local delta_text: string? = if opts ~= nil then non_empty(opts.delta) else nil
	if delta_text ~= nil then
		table.insert(items, caption(delta_text, tone))
	end
	return card(items, {
		surface = if opts ~= nil then opts.surface else nil,
		spacing = if opts ~= nil and opts.spacing ~= nil then opts.spacing else "none",
		grow = if opts ~= nil then opts.grow else nil,
	})
end

local function details(rows: { DetailItem }, opts: DetailsOptions?): heiko.Piece
	local compact = opts ~= nil and opts.compact == true
	local lines: { heiko.Piece } = {}
	for _, item in rows do
		local value_piece: heiko.Piece = if type(item.value) == "string"
			then body(item.value :: string)
			else item.value :: heiko.Piece
		if compact then
			table.insert(lines, stack({ caption(item.label, "neutral"), value_piece }, "none"))
		else
			table.insert(lines, between({ caption(item.label, "neutral"), value_piece }, "normal", "center"))
		end
	end
	return stack(lines, if opts ~= nil and opts.spacing ~= nil then opts.spacing else "small")
end

local function table_view(
	headers: { read [number]: string | heiko.Piece },
	rows: { { string | heiko.Piece } },
	opts: TableOptions?
): heiko.Piece
	local cell_spacing: Spacing = if opts ~= nil and opts.spacing ~= nil then opts.spacing else "normal"
	local row_spacing: Spacing = if opts ~= nil and opts.row_spacing ~= nil then opts.row_spacing else "none"
	local lines: { heiko.Piece } = {}

	if #headers > 0 then
		local head_cells: { heiko.Piece } = {}
		for _, label in headers do
			if type(label) == "string" then
				table.insert(head_cells, ui.style(ui.text(label), { text = "caption", grow = true }))
			else
				table.insert(head_cells, ui.style(ui.stack({ label :: heiko.Piece }), { grow = true }))
			end
		end
		table.insert(
			lines,
			ui.style(ui.row(head_cells), { surface = "table_head", spacing = cell_spacing, align = "center" })
		)
	end

	if #rows == 0 then
		local empty_msg: string? = if opts ~= nil then non_empty(opts.empty) else nil
		if empty_msg ~= nil then
			local empty_tone = if opts ~= nil then opts.empty_tone else nil
			table.insert(lines, caption(empty_msg, empty_tone))
		end
	else
		local reveals = if opts ~= nil and opts.reveals ~= nil then opts.reveals else {}
		for index, row_cells in rows do
			local rendered_cells: { heiko.Piece } = {}
			for _, cell in row_cells do
				if type(cell) == "string" then
					table.insert(rendered_cells, ui.style(ui.text(cell), { text = "body", grow = true }))
				else
					table.insert(rendered_cells, ui.style(ui.row({ cell :: heiko.Piece }), { grow = true }))
				end
			end
			local line = ui.style(ui.row(rendered_cells), {
				surface = "table_row", spacing = cell_spacing, align = "center", reveal = reveals[index],
			})
			table.insert(lines, if opts ~= nil and opts.around ~= nil then opts.around(index, line) else line)
		end
	end

	local style: heiko.Style = { spacing = row_spacing }
	if opts ~= nil and opts.surface ~= nil then
		style.surface = opts.surface
	end
	return ui.style(ui.stack(lines), style)
end

local function section(title_text: string, children: { heiko.Piece }, opts: SectionOptions?): heiko.Piece
	local items: { heiko.Piece } = {}
	local actions = if opts ~= nil then opts.actions else nil
	local heading_piece = title(title_text)
	if actions ~= nil and #actions > 0 then
		local actions_piece = if #actions == 1 then actions[1] else action_row(actions)
		table.insert(items, between({ heading_piece, actions_piece }, "normal", "center"))
	else
		table.insert(items, heading_piece)
	end
	if opts ~= nil and opts.subtitle ~= nil then
		if type(opts.subtitle) == "string" then
			local sub = non_empty(opts.subtitle)
			if sub ~= nil then
				table.insert(items, caption(sub))
			end
		else
			table.insert(items, opts.subtitle :: heiko.Piece)
		end
	end
	for _, child in children do
		table.insert(items, child)
	end
	local style: heiko.Style = {
		spacing = if opts ~= nil and opts.spacing ~= nil then opts.spacing else "small",
	}
	if opts ~= nil and opts.surface ~= nil then
		style.surface = opts.surface
	end
	return ui.style(ui.stack(items), style)
end

local function tabs(items: { TabItem }, active_id: string, on_select: (string) -> heiko.Action): heiko.Piece
	local buttons: { heiko.Piece } = {}
	for _, item in items do
		local style: heiko.Style = {
			variant = "tab",
			selected = item.id == active_id,
			accessible_name = item.label,
		}
		local badge_text = non_empty(item.badge)
		if badge_text ~= nil then
			style.badge = badge_text
		end
		if item.disabled == true then
			style.disabled = true
		end
		table.insert(buttons, ui.style(ui.button(item.label, on_select(item.id), item.key or ("tab-" .. item.id)), style))
	end
	return ui.style(ui.row(buttons), { spacing = "small", align = "center" })
end

local function bars(label: string, fraction: number, opts: BarsOptions?): heiko.Piece
	local share = math.floor(math.clamp(fraction, 0, 1) * 1000 + 0.5)
	local value = if opts ~= nil then non_empty(opts.value) else nil
	local bar = ui.style(ui.text(""), {
		meter = tostring(share) .. "/1000", tone = if opts ~= nil then opts.tone else nil,
	})
	local words = if value then between({ body(label), caption(value) }, "normal", "center") else body(label)
	return ui.style(ui.stack({ words, bar }), { spacing = "small", grow = if opts ~= nil then opts.grow else nil })
end

local function toggle(
	label: string,
	checked: boolean,
	on_toggle: heiko.Action,
	key: string?,
	accessible_name: string?
): heiko.Piece
	return ui.style(ui.button(label, on_toggle, key), {
		variant = "check",
		selected = checked,
		accessible_name = accessible_name or label,
	})
end

local function choice(
	label: string?,
	options: { ChoiceOption | string },
	selected: string,
	on_select: (string) -> heiko.Action,
	key: string?
): heiko.Piece
	local prefix = non_empty(key) or "choice"
	local buttons: { heiko.Piece } = {}
	for _, raw in options do
		local opt_id: string
		local opt_label: string
		local opt_disabled = false
		if type(raw) == "string" then
			opt_id = raw
			opt_label = raw
		else
			local opt = raw :: ChoiceOption
			opt_id = opt.id
			opt_label = opt.label
			opt_disabled = opt.disabled == true
		end
		local style: heiko.Style = {
			variant = "segment",
			selected = opt_id == selected,
			accessible_name = opt_label,
		}
		if opt_disabled then
			style.disabled = true
		end
		table.insert(buttons, ui.style(ui.button(opt_label, on_select(opt_id), prefix .. "-" .. opt_id), style))
	end
	local segmented = ui.style(ui.row(buttons), { surface = "segmented", spacing = "none", align = "center" })
	local label_text = non_empty(label)
	if label_text ~= nil then
		return stack({ caption(label_text), segmented }, "small")
	end
	return segmented
end

local function field(label: string, field_name: string, opts: FieldOptions?): heiko.Piece
	local input_key = if opts ~= nil and non_empty(opts.key) ~= nil then opts.key :: string else field_name
	local input_piece = if opts ~= nil and opts.input ~= nil
		then opts.input
		else ui.input(input_key, label, field_name)
	local hint_text: string? = if opts ~= nil then non_empty(opts.hint) else nil
	local err_piece = if opts ~= nil then error_banner(opts.error) else nil
	if hint_text == nil and err_piece == nil then
		return input_piece
	end
	local items: { heiko.Piece } = { input_piece }
	if hint_text ~= nil then
		table.insert(items, caption(hint_text))
	end
	if err_piece ~= nil then
		table.insert(items, err_piece)
	end
	return stack(items, "small")
end

export type AsyncActionSpec = {
	phase: string,
	pending_phase: string,
	done_phase: string,
	ready_phase: string?,
	pending_text: string,
	done_text: string,
	failed_text: string,
	error: any?,
	can_trigger: boolean,
	can_retry: boolean?,
	button_label: string,
	button_action: heiko.Action,
	button_key: string,
	button_variant: ButtonVariant?,
}

local function async_action(spec: AsyncActionSpec): heiko.Piece?
	local ready_phase = spec.ready_phase or "ready"
	local items: { heiko.Piece } = {}
	local function make_button(): heiko.Piece
		local btn = ui.button(spec.button_label, spec.button_action, spec.button_key)
		if spec.button_variant ~= nil then
			return ui.style(btn, { variant = spec.button_variant })
		end
		return btn
	end

	if spec.phase == spec.pending_phase then
		table.insert(items, ui.style(ui.text(spec.pending_text), { text = "caption", tone = "info" }))
	elseif spec.phase == spec.done_phase then
		table.insert(items, ui.style(ui.text(spec.done_text), { text = "caption", tone = "good" }))
	elseif spec.phase == "failed" then
		table.insert(items, ui.style(ui.text(spec.failed_text), { text = "caption", tone = "bad" }))
		local err = non_empty(spec.error)
		if err ~= nil then
			table.insert(items, ui.style(ui.text(err), { tone = "bad" }))
		end
		if spec.can_trigger and spec.can_retry == true then
			table.insert(items, make_button())
		end
	elseif spec.phase == ready_phase and spec.can_trigger then
		table.insert(items, make_button())
	end

	if #items == 0 then
		return nil
	end
	return stack(items, "small")
end

local function setting_row(opts: SettingRowOptions): heiko.Piece
	local compact = opts.compact == true
	local title_style: heiko.Style = {
		text = if opts.heading then "heading" else "body",
	}
	local desc = non_empty(opts.description)
	local label_col: heiko.Piece
	if desc ~= nil then
		local stack_style: heiko.Style = { spacing = "none" }
		if not compact then
			stack_style.grow = true
		end
		label_col = ui.style(ui.stack({ ui.style(ui.text(opts.title), title_style), caption(desc) }), stack_style)
	else
		if not compact then
			title_style.grow = true
		end
		label_col = ui.style(ui.text(opts.title), title_style)
	end
	if compact then
		local style: heiko.Style = { spacing = "small" }
		if opts.surface ~= nil then
			style.surface = opts.surface
		end
		return ui.style(ui.stack({ label_col, opts.control }), style)
	end
	local style: heiko.Style = { justify = "between", align = "center", spacing = "normal" }
	if opts.surface ~= nil then
		style.surface = opts.surface
	end
	return ui.style(ui.row({ label_col, opts.control }), style)
end

local function select_control(opts: SelectOptions): heiko.Piece
	local trigger_label = if opts.open then opts.current_label .. " ▴" else opts.current_label .. " ▾"
	local trigger = ui.style(ui.button(trigger_label, opts.toggle_action, "toggle-" .. opts.key), {
		variant = "secondary",
		selected = opts.open == true,
		accessible_name = non_empty(opts.accessible_name) or (opts.title .. ": " .. opts.current_label),
	})
	local header_row = setting_row({
		title = opts.title,
		description = opts.description,
		control = trigger,
		compact = opts.compact,
		heading = opts.heading,
		surface = opts.surface,
	})
	if opts.open and #opts.options > 0 then
		local items: { heiko.Piece } = {}
		for index, option in ipairs(opts.options) do
			local label = option.label
			local detail = non_empty(option.detail)
			if detail ~= nil then
				label ..= " · " .. detail
			end
			local opt_key = non_empty(option.key) or (opts.key .. "-" .. tostring(index))
			table.insert(
				items,
				ui.style(ui.button(label, option.action, opt_key), {
					variant = "ghost",
					selected = option.selected == true,
					accessible_name = option.label,
				})
			)
		end
		return stack({ header_row, ui.style(ui.stack(items), { surface = "inset", spacing = "none" }) }, "small")
	end
	return header_row
end

local function badge(text: string, tone: Tone?, hot: boolean?): heiko.Piece
	local piece = ui.badge(text, hot)
	if tone ~= nil then
		return ui.style(piece, { tone = tone })
	end
	return piece
end

-- Elm-style composable style & message-lifting helpers.
local function style(piece: heiko.Piece, overrides: heiko.Style): heiko.Piece
	return ui.style(piece, overrides)
end

local function map(piece: heiko.Piece, lift: (heiko.Action) -> heiko.Action): heiko.Piece
	return ui.map(piece, lift)
end

local function grow(piece: heiko.Piece): heiko.Piece
	return ui.style(piece, { grow = true })
end

local function surface(piece: heiko.Piece, kind: Surface): heiko.Piece
	return ui.style(piece, { surface = kind })
end

local function max_width(piece: heiko.Piece, width: number): heiko.Piece
	return ui.style(piece, { max_width = width })
end

-- An absent catalog leaves built-ins available during startup.
local function enabled(window: heiko.Window, plugin: string): boolean
	local plugins: { string }? = window.state.enabled_plugins
	return plugins == nil or table.find(plugins, plugin) ~= nil
end

return table.freeze({
	INSPECTOR_DRAWER = "inspector-drawer",
	enabled = enabled,
	initial = initial,
	style = style,
	map = map,
	grow = grow,
	surface = surface,
	max_width = max_width,
	badge = badge,
	non_empty = non_empty,
	dispatch = dispatch,
	change_kind_letter = change_kind_letter,
	find_card = find_card,
	truncate = truncate,
	heading = heading,
	title = title,
	display_title = display_title,
	body = body,
	caption = caption,
	mono = mono,
	error_banner = error_banner,
	empty_state = empty_state,
	run_label = run_label,
	run_tone = run_tone,
	status_tone = status_tone,
	row = row,
	with_trailing = with_trailing,
	stack = stack,
	actions = actions,
	between = between,
	card = card,
	button = button,
	tool_line = tool_line,
	action_row = action_row,
	async_action = async_action,
	chunk_rows = chunk_rows,
	confirm_row = confirm_row,
	page_header = page_header,
	header = header,
	empty = empty,
	alert = alert,
	metric = metric,
	details = details,
	table = table_view,
	section = section,
	tabs = tabs,
	bars = bars,
	toggle = toggle,
	choice = choice,
	field = field,
	setting_row = setting_row,
	select = select_control,
	row_id = row_id,
	virtual_list = virtual_list,
})
