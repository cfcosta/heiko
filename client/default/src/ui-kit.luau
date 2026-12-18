--!strict

local heiko = require("@heiko")
local ui = heiko.ui

export type Tone = "neutral" | "good" | "warn" | "bad" | "info"
-- The one word the host sends for a run's state (`RunDisplay::word` in
-- heiko-ui-state).
export type RunWord = "working" | "asks" | "ready" | "flagged" | "held" | "failed" | "stopped" | "landed" | "done"
-- The five states most screens tell apart. Each is a mark's name too.
export type RunGroup = "working" | "waiting" | "done" | "failed" | "stopped"
export type Spacing = "none" | "small" | "normal" | "large"
export type Align = "start" | "center" | "end"
export type Surface = "none" | "card" | "panel" | "inset" | "segmented" | "drop_zone" | "table_head"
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
	rows: { T },
	anchor_index: number?,
	locate: ((string) -> number?)?,
	viewport: heiko.VirtualViewport?,
	empty: (string | heiko.Piece)?,
	render_row: (T, number) -> heiko.VirtualRow?,
}

export type CardOptions = {
	spacing: Spacing?,
	surface: Surface?,
	align: Align?,
	max_width: number?,
	grow: boolean?,
}

export type TableOptions = {
	spacing: Spacing?,
	row_spacing: Spacing?,
	empty: string?,
	surface: Surface?,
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
	ticks: number?,
	value: string?,
	tone: Tone?,
	text: ("caption" | "body" | "mono")?,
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

-- The card of the call `call_id` among a view's cards, when the view is
-- there and has one.
local function find_card<C>(view: { cards: { C } }?, call_id: string): C?
	if view == nil then
		return nil
	end
	for _, card in view.cards do
		local entry = (card :: unknown) :: CallCard
		if entry.call_id == call_id then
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

-- How each run word is grouped by a screen that tells fewer states
-- apart. `group` is the five most screens draw and name; `board` is the
-- mark the issues board draws and `inbox` the mark the inbox draws. A
-- screen that tells all nine apart uses the word itself as the mark.
local RUN_WORDS: { [string]: { group: RunGroup, board: string, inbox: string } } = {
	working = { group = "working", board = "working", inbox = "working" },
	asks = { group = "waiting", board = "asks", inbox = "asks" },
	ready = { group = "waiting", board = "ready", inbox = "ready" },
	flagged = { group = "waiting", board = "asks", inbox = "failed" },
	held = { group = "waiting", board = "asks", inbox = "ready" },
	failed = { group = "failed", board = "failed", inbox = "failed" },
	stopped = { group = "stopped", board = "stopped", inbox = "stopped" },
	landed = { group = "done", board = "done", inbox = "ready" },
	done = { group = "done", board = "done", inbox = "done" },
}

local RUN_GROUPS: { [RunGroup]: { label: string, tone: Tone } } = {
	working = { label = "Working", tone = "info" },
	waiting = { label = "Waiting", tone = "warn" },
	done = { label = "Done", tone = "good" },
	failed = { label = "Failed", tone = "bad" },
	stopped = { label = "Stopped", tone = "neutral" },
}

-- The group a run's word falls in: one of the five, or the mark the
-- issues board (`"board"`) or the inbox (`"inbox"`) draws for it. A word
-- the host does not send reads as stopped.
local function run_group(word: string, by: ("board" | "inbox")?): string
	local entry = RUN_WORDS[word]
	if entry == nil then
		return "stopped"
	elseif by == "board" then
		return entry.board
	elseif by == "inbox" then
		return entry.inbox
	end
	return entry.group
end

-- What a person reads for a run's word: its group's name.
local function run_label(word: string): string
	return RUN_GROUPS[run_group(word) :: RunGroup].label
end

local function run_tone(word: string): Tone
	return RUN_GROUPS[run_group(word) :: RunGroup].tone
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
	end
	return ui.style(ui.stack(items), style)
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

local function empty(title_text: string, detail: string?): heiko.Piece
	local detail_text = non_empty(detail)
	if detail_text ~= nil then
		return stack({
			body(title_text),
			caption(detail_text),
		}, "small")
	end
	return caption(title_text)
end

local function table_view(
	headers: { string },
	rows: { { string | heiko.Piece } },
	opts: TableOptions?
): heiko.Piece
	local cell_spacing: Spacing = if opts ~= nil and opts.spacing ~= nil then opts.spacing else "normal"
	local row_spacing: Spacing = if opts ~= nil and opts.row_spacing ~= nil then opts.row_spacing else "small"
	local lines: { heiko.Piece } = {}

	if #headers > 0 then
		local head_cells: { heiko.Piece } = {}
		for _, label in headers do
			table.insert(head_cells, ui.style(ui.text(label), { text = "caption", grow = true }))
		end
		table.insert(
			lines,
			ui.style(ui.row(head_cells), { surface = "table_head", spacing = cell_spacing, align = "center" })
		)
	end

	if #rows == 0 then
		local empty_msg: string? = if opts ~= nil then non_empty(opts.empty) else nil
		if empty_msg ~= nil then
			table.insert(lines, caption(empty_msg))
		end
	else
		for _, row_cells in rows do
			local rendered_cells: { heiko.Piece } = {}
			for _, cell in row_cells do
				if type(cell) == "string" then
					table.insert(rendered_cells, ui.style(ui.text(cell), { text = "body", grow = true }))
				else
					table.insert(rendered_cells, ui.style(ui.row({ cell :: heiko.Piece }), { grow = true }))
				end
			end
			table.insert(lines, ui.style(ui.row(rendered_cells), { spacing = cell_spacing, align = "center" }))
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
	local ticks = if opts ~= nil and type(opts.ticks) == "number" then math.max(1, math.floor(opts.ticks)) else 20
	local clamped = math.clamp(fraction, 0, 1)
	local filled = math.clamp(math.floor(clamped * ticks + 0.5), 0, ticks)
	local meter_value = tostring(filled) .. "/" .. tostring(ticks)
	local value_text: string? = if opts ~= nil then non_empty(opts.value) else nil
	local display = if value_text ~= nil then label .. "  " .. value_text else label
	local style: heiko.Style = {
		text = if opts ~= nil and opts.text ~= nil then opts.text else "caption",
		meter = meter_value,
	}
	if opts ~= nil and opts.tone ~= nil then
		style.tone = opts.tone
	end
	return ui.style(ui.text(display), style)
end

local function toggle(label: string, checked: boolean, on_toggle: heiko.Action, key: string?): heiko.Piece
	return ui.style(ui.button(label, on_toggle, key), {
		variant = "check",
		selected = checked,
		accessible_name = label,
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

return table.freeze({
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
	run_group = run_group,
	run_label = run_label,
	run_tone = run_tone,
	status_tone = status_tone,
	row = row,
	stack = stack,
	between = between,
	card = card,
	button = button,
	action_row = action_row,
	async_action = async_action,
	chunk_rows = chunk_rows,
	confirm_row = confirm_row,
	page_header = page_header,
	header = header,
	empty = empty,
	table = table_view,
	section = section,
	tabs = tabs,
	bars = bars,
	toggle = toggle,
	choice = choice,
	field = field,
	setting_row = setting_row,
	select = select_control,
	virtual_list = virtual_list,
})
