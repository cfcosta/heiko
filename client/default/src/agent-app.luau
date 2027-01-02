--!strict
-- An app describes the page. Only this renderer can make client actions.
local heiko = require("@heiko")
local ui = heiko.ui
local app_chat = require("./app-chat")
local kit = require("./ui-kit")
local sidebar = require("./sidebar")
local tabs = require("./tabs")

type Tone = kit.Tone
type ButtonKind = "primary" | "plain" | "ghost"
type FieldKind = "text" | "number" | "date"
type ChoiceStyle = "pills" | "dropdown"
type ChartKind = "bar" | "horizontal_bar" | "line" | "columns"
type Face = { agent: string?, app: string?, icon: string?, number: number? }
type Span = { from: number, to: number, label: string?, tone: Tone? }
type Lane = { title: string, face: Face?, detail: string?, spans: { Span }, share: number? }

type DetailRow = {
	label: string,
	value: Piece,
}

type BoardColumn = {
	title: string,
	badge: string?,
	items: { Piece },
}

type ChartPoint = {
	label: string,
	value: number,
	tone: Tone?,
}

type TimelineItem = {
	date: string,
	title: string,
	detail: string?,
	badge: string?,
	tone: Tone?,
	record: string?,
	children: { Piece },
}

type Piece = { piece: "stack" | "row", children: { Piece } }
	| { piece: "title", text: string, subtitle: string?, face: Face? }
	| {
		piece: "item",
		title: string,
		face: Face?,
		detail: string?,
		note: string?,
		card: boolean?,
		record: string?,
		children: { Piece }?,
	}
	| { piece: "tile", label: string, text: string, faces: { Face }?, notes: { { text: string, face: Face? } }? }
	| { piece: "lanes", from: number, to: number, ticks: { { at: number, label: string } }?, rows: { Lane }, share: string? }
	| { piece: "open", label: string, kind: ButtonKind? }
	| { piece: "card", children: { Piece }, record: string? }
	| { piece: "heading", text: string }
	| { piece: "text", text: string }
	| { piece: "prose", markdown: string }
	| { piece: "mono", text: string }
	| { piece: "code", lang: string?, text: string }
	| { piece: "rule" }
	| { piece: "empty", text: string }
	| { piece: "badge", text: string, hot: boolean? }
	| { piece: "progress", value: number, label: string?, tone: Tone? }
	| { piece: "alert", tone: Tone?, title: string?, text: string }
	| { piece: "metric", label: string, value: string, delta: string?, tone: Tone? }
	| { piece: "details", rows: { DetailRow } }
	| { piece: "board", columns: { BoardColumn } }
	| { piece: "disclosure", title: string, open: boolean?, children: { Piece } }
	| { piece: "switch", label: string, detail: string?, on: boolean?, action: string?, args: any? }
	| {
		piece: "choice",
		id: string,
		label: string?,
		options: { string },
		initial: string?,
		multi: boolean?,
		style: ChoiceStyle?,
		keep: boolean?,
	}
	| { piece: "chart", kind: ChartKind?, title: string?, series: { ChartPoint }, unit: string? }
	| { piece: "timeline", items: { TimelineItem } }
	| { piece: "drawer", trigger: string, title: string, kind: ButtonKind?, children: { Piece } }
	| { piece: "table", head: { string }, rows: { { Piece } }, records: { string }?, sortable: boolean?, searchable: boolean? }
	| {
		piece: "input",
		id: string,
		placeholder: string?,
		initial: string?,
		multiline: boolean?,
		keep: boolean?,
		kind: FieldKind?,
		prefix: string?,
		suffix: string?,
	}
	| { piece: "csv", label: string }
	| { piece: "button", label: string, kind: ButtonKind?, confirm: string? }

type TableSort = {
	column: number,
	desc: boolean,
}

-- A record as an agent left it.
type Mark = { name: string, by: string }

type View = {
	title: string,
	pages: { string },
	selected: number,
	token: string,
	body: Piece,
	aside: Piece?,
	-- The records an agent changed last, and the one a step led to.
	marks: { [string]: Mark }?,
	shown: { record: string, count: number }?,
	-- The names of the records on the page, and those that the next message
	-- to the agent is about.
	records: { [string]: string }?,
	pointed: { string }?,
	can_restore: boolean,
	-- Who published this version. None when the person brought it back.
	changed_by: string?,
	choices: { [string]: string }?,
	disclosures: { number }?,
	table_sorts: { [string]: TableSort }?,
	table_filters: { [string]: string }?,
	draft_limit: number?,
	draft: { count: number, review: { index: number, page: string, labels: { string } }? }?,
} & ({ confirm: true, pending: nil, error: nil }
	| { confirm: nil, pending: true, error: nil }
	| { confirm: nil, pending: nil, error: string? })

type Request = { op: "select", page: number }
	| { op: "press", button: number }
	| { op: "open", link: number }
	| { op: "show_step", record: string }
	| { op: "point", record: string }
	| { op: "export", download: number }
	| { op: "pick_choice", id: string, value: string }
	| { op: "toggle_disclosure", index: number }
	| { op: "sort_table", table: number, column: number }
	| { op: "review_draft" | "close_draft" | "discard_draft" | "ask_to_restore" | "restore" | "cancel" }

local function action(view: View, request: Request): heiko.Action
	return { kind = "agent_app", token = view.token, action = request }
end

local MAX_APP_OVERLAYS = 120

local ASIDE = 332

local function can_add_overlay(overlays: { heiko.Overlay }?): boolean
	return overlays ~= nil and #overlays < MAX_APP_OVERLAYS
end

local function button_variant(kind: ButtonKind?): "primary" | "secondary" | "ghost"
	if kind == "primary" then
		return "primary"
	elseif kind == "ghost" then
		return "ghost"
	end
	return "secondary"
end

-- A leading action and subtitle describe one record. Keep the pair
-- together even when a table collapses into a list.
local function subject(cell: Piece): boolean
	if cell.piece ~= "stack" or #cell.children ~= 2 then return false end
	local first, second = cell.children[1], cell.children[2]
	return first.piece == "button" and first.kind == "ghost" and second.piece == "text"
end

-- Short controls can share a line even when form fields must stack.
-- Leave room for the input and reserve touch padding on each button.
local function fits_line(items: { Piece }, width: number): boolean
	for i, item in items do
		if i == 1 and item.piece == "input" then
			width -= 160
		elseif item.piece == "button" or item.piece == "csv" then
			local padding = if item.piece == "button" and item.kind == "ghost" then 22 else 36
			width -= padding + #item.label * 8
		elseif item.piece == "drawer" then
			local padding = if item.kind == "ghost" then 22 else 36
			width -= padding + #item.trigger * 8
		else
			return false
		end
	end
	return width >= 0
end

local function face_piece(face: Face, size: ("title" | "heading")?): heiko.Piece
	if face.number then
		return ui.badge(tostring(face.number), false)
	elseif face.icon then
		return ui.style(ui.text(""), { icon = face.icon })
	end
	local mark = if face.agent then sidebar.face(face.agent, false) else "app:" .. (face.app or "")
	return ui.style(ui.text(""), { mark = mark, text = size })
end

local LANE_NAME, LANE_SHARE = 190, 64

-- Spans in the order of time, each after the one before it.
local function spans_of(lane: Lane, from: number, to: number): { heiko.TrackSpan }
	-- What the host sends is read-only.
	local sorted: { Span } = {}
	for _, span in lane.spans do table.insert(sorted, span) end
	table.sort(sorted, function(a: Span, b: Span): boolean
		return a.from < b.from
	end)
	local spans: { heiko.TrackSpan } = {}
	local reached = 0
	for _, span in sorted do
		local start = math.clamp((span.from - from) / (to - from), reached, 1)
		local stop = math.clamp((span.to - from) / (to - from), start, 1)
		reached = stop
		table.insert(spans, { from = start, to = stop, label = span.label, tone = span.tone })
	end
	return spans
end

-- Marks start at their time and end where the next one starts.
local function marks_of(ticks: { { at: number, label: string } }, from: number, to: number): { heiko.TrackSpan }
	local spans: { heiko.TrackSpan } = {}
	for index, tick in ticks do
		local after = ticks[index + 1]
		local start = math.clamp((tick.at - from) / (to - from), 0, 1)
		local stop = if after then math.clamp((after.at - from) / (to - from), start, 1) else 1
		table.insert(spans, { from = start, to = stop, label = tick.label, bare = true })
	end
	return spans
end

local function share_bar(name: string, share: number): heiko.Piece
	local part = math.clamp(share / 100, 0, 1)
	return ui.track({
		label = `{name}: {share}%`, height = 5,
		spans = {
			{ from = 0, to = part, tone = if share >= 90 then "warn" else "info" },
			{ from = part, to = 1 },
		},
	})
end

local function wide(piece: heiko.Piece, width: number?): heiko.Piece
	return ui.style(ui.stack({ piece }), if width then { width = width } else { grow = true })
end

local function lanes_piece(node: { from: number, to: number, ticks: { { at: number, label: string } }?, rows: { Lane }, share: string? }, compact: boolean): heiko.Piece
	local lines: { heiko.Piece } = {}
	local ticks = ui.track({ label = "", height = 16, spans = marks_of(node.ticks or {}, node.from, node.to) })
	local shares = false
	for _, lane in node.rows do shares = shares or lane.share ~= nil end
	if compact then
		table.insert(lines, ticks)
	else
		local head = { wide(ui.text(""), LANE_NAME), wide(ticks) }
		if shares then table.insert(head, wide(kit.caption(node.share or ""), LANE_SHARE)) end
		table.insert(lines, kit.row(head, "normal", "center"))
	end
	for _, lane in node.rows do
		local words: { heiko.Piece } = { kit.heading(lane.title) }
		if lane.detail then table.insert(words, kit.caption(lane.detail)) end
		local name: { heiko.Piece } = { ui.style(ui.stack(words), { spacing = "none", grow = true }) }
		if lane.face then table.insert(name, 1, face_piece(lane.face, "heading")) end
		local said: { string } = { lane.title .. (if lane.detail then ", " .. lane.detail else "") }
		for _, span in lane.spans do
			if span.label then table.insert(said, span.label) end
		end
		local track = ui.track({ label = table.concat(said, ". "), height = 30, spans = spans_of(lane, node.from, node.to) })
		local line: heiko.Piece
		if compact then
			if lane.share then table.insert(name, wide(share_bar(lane.title, lane.share), LANE_SHARE)) end
			line = kit.stack({ kit.row(name, "small", "center"), track }, "small")
		else
			local parts = { wide(kit.row(name, "small", "center"), LANE_NAME), wide(track) }
			if lane.share then
				table.insert(parts, wide(share_bar(lane.title, lane.share), LANE_SHARE))
			elseif shares then
				table.insert(parts, wide(ui.text(""), LANE_SHARE))
			end
			line = kit.row(parts, "normal", "center")
		end
		table.insert(lines, ui.rule())
		table.insert(lines, line)
	end
	return kit.stack(lines, "small")
end

local function columns_piece(series: { ChartPoint }, unit: string, highest: number, format: (number) -> string): heiko.Piece
	local bars: { heiko.Piece } = {}
	for _, point in series do
		local part = if highest > 0 then math.clamp(point.value / highest, 0, 1) else 0
		table.insert(bars, ui.style(ui.stack({
			ui.track({
				label = `{point.label}: {format(point.value)}{unit}`,
				height = 64, upright = true,
				spans = { { from = 0, to = part, tone = point.tone } },
			}),
			kit.caption(point.label),
		}), { grow = true, spacing = "small", align = "center" }))
	end
	return kit.row(bars, "small", "end")
end

local function piece_text(node: Piece): string
	if node.piece == "text" or node.piece == "mono" or node.piece == "heading"
		or node.piece == "badge" or node.piece == "empty" or node.piece == "code" then
		return node.text
	elseif node.piece == "prose" then
		return node.markdown
	elseif node.piece == "button" or node.piece == "csv" or node.piece == "switch" or node.piece == "open" then
		return node.label or ""
	elseif node.piece == "title" then
		return node.text
	elseif node.piece == "tile" then
		return node.label .. " " .. node.text
	elseif node.piece == "item" then
		local parts: { string } = { node.title, node.detail or "", node.note or "" }
		for _, child in node.children or {} do table.insert(parts, piece_text(child)) end
		return table.concat(parts, " ")
	elseif node.piece == "metric" then
		return node.label .. " " .. node.value .. (if node.delta then " " .. node.delta else "")
	elseif node.piece == "progress" then
		return (node.label or "") .. " " .. tostring(node.value) .. "%"
	elseif node.piece == "alert" then
		return (if node.title then node.title .. " " else "") .. node.text
	elseif node.piece == "drawer" then
		return node.trigger .. " " .. node.title
	elseif node.piece == "disclosure" then
		return node.title
	elseif node.piece == "choice" then
		return (node.label or node.id) .. " " .. (node.initial or "")
	elseif node.piece == "input" then
		return node.id
	elseif node.piece == "stack" or node.piece == "row" or node.piece == "card" then
		local parts: { string } = {}
		for _, child in node.children do
			local text = piece_text(child)
			if text ~= "" then table.insert(parts, text) end
		end
		return table.concat(parts, " ")
	elseif node.piece == "details" then
		local parts: { string } = {}
		for _, detail_row in node.rows do
			table.insert(parts, detail_row.label .. " " .. piece_text(detail_row.value))
		end
		return table.concat(parts, " ")
	end
	return ""
end

local function sort_number(raw: string): number?
	local trimmed = string.match(raw, "^%s*(.-)%s*$") or ""
	local cleaned = string.gsub(trimmed, "^[$€£]", "")
	cleaned = string.gsub(cleaned, ",", "")
	cleaned = string.gsub(cleaned, "%%$", "")
	local mult = 1
	local last = string.sub(cleaned, -1)
	if last == "k" or last == "K" then
		mult = 1000
		cleaned = string.sub(cleaned, 1, -2)
	elseif last == "m" or last == "M" then
		mult = 1000000
		cleaned = string.sub(cleaned, 1, -2)
	end
	local parsed = tonumber(cleaned)
	if parsed ~= nil then
		return parsed * mult
	end
	return nil
end

local function format_number(value: number): string
	local whole = value == math.floor(value)
	local formatted = string.format(if whole then "%.0f" else "%.2f", value)
	local sign, digits, rest = string.match(formatted, "^(-?)(%d+)(.*)$")
	if not digits or not sign or not rest then return formatted end
	local grouped = string.gsub(string.reverse(digits), "(%d%d%d)", "%1,")
	return sign .. (string.gsub(string.reverse(grouped), "^,", "")) .. rest
end

local function choice_selected(current: string, option: string, multi: boolean): boolean
	if not multi then
		return current == option
	end
	for part in string.gmatch(current, "[^,]+") do
		local trimmed = string.match(part, "^%s*(.-)%s*$")
		if trimmed == option then
			return true
		end
	end
	return false
end

local function render(
	view: View,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: { [string]: heiko.Piece },
	overlays: { heiko.Overlay }?
): heiko.Piece
	local phone = window.state.phone_navigation ~= nil
	local width = window.viewport.width - app_chat.width(window) - (if phone then 40 else 300)
	-- What stands beside the page goes under it when there is no room.
	local beside = view.aside ~= nil and not phone and width >= 800
	if beside then width -= ASIDE end
	local compact = width < 520
	local draft = view.draft
	if draft and draft.review then
		local review = draft.review
		local fields = {
			kit.body("Copy anything you want to keep. This text stays in this window."),
		}
		if draft.count > 1 then
			table.insert(fields, kit.between({
				kit.caption(`Draft {review.index} of {draft.count}`),
				kit.button("Next draft", action(view, { op = "review_draft" }), "app-draft-next", "secondary"),
			}, "small", "center"))
		end
		for index, label in review.labels do
			table.insert(fields, kit.caption(label))
			table.insert(fields, assert(children["native/previous-field-" .. index]))
		end
		table.insert(fields, kit.button("Discard old draft", action(view, { op = "discard_draft" }), "app-draft-discard", "ghost"))
		return ui.with_header(kit.between({
			kit.heading("Unsent text · " .. review.page),
			kit.button("Close", action(view, { op = "close_draft" }), "app-draft-close", "secondary"),
		}, "small"), kit.stack(fields, "small"))
	end
	local locked = view.pending == true or view.confirm == true
	local ordinal, downloads, table_ordinal, disclosure_ordinal, drawer_ordinal, links = 0, 0, 0, 0, 0, 0

	-- Advance every server-tracked ordinal in exact Page::pieces() pre-order
	-- when a subtree is hidden (collapsed disclosure or filtered table row).
	local function advance_tree(node: Piece)
		if node.piece == "button" or node.piece == "switch" or node.piece == "tile" then
			ordinal += 1
		elseif node.piece == "open" then
			links += 1
		elseif node.piece == "item" then
			for _, child in node.children or {} do
				advance_tree(child)
			end
		elseif node.piece == "csv" then
			downloads += 1
		elseif node.piece == "table" then
			table_ordinal += 1
			for _, cells in node.rows do
				for _, cell in cells do
					advance_tree(cell)
				end
			end
		elseif node.piece == "disclosure" then
			disclosure_ordinal += 1
			for _, child in node.children do
				advance_tree(child)
			end
		elseif node.piece == "drawer" then
			drawer_ordinal += 1
			for _, child in node.children do
				advance_tree(child)
			end
		elseif node.piece == "stack" or node.piece == "row" or node.piece == "card" then
			for _, child in node.children do
				advance_tree(child)
			end
		elseif node.piece == "details" then
			for _, detail_row in node.rows do
				advance_tree(detail_row.value)
			end
		elseif node.piece == "board" then
			for _, col in node.columns do
				for _, item in col.items do
					advance_tree(item)
				end
			end
		elseif node.piece == "timeline" then
			for _, item in node.items do
				for _, child in item.children do
					advance_tree(child)
				end
			end
		end
	end

	-- A page can draw one record in several places, and each control needs a
	-- key of its own.
	local placed: { [string]: number } = {}
	local function key_for(kind: string, record: string): string
		local key = kind .. "-" .. record
		local at = (placed[key] or 0) + 1
		placed[key] = at
		return if at > 1 then key .. "-" .. at else key
	end

	-- A press on a record puts it in the next message to the agent.
	local function pointable(record: string?, piece: heiko.Piece): heiko.Piece
		local name = if record ~= nil and view.records ~= nil then view.records[record] else nil
		if record == nil or name == nil then
			return piece
		end
		if name == "" then name = record end
		local pointed = view.pointed ~= nil and table.find(view.pointed, record) ~= nil
		local label = if pointed then "Leave " .. name .. " out of the message" else "Ask about " .. name
		return ui.press(piece, ui.button(
			label, action(view, { op = "point" :: "point", record = record }), key_for("app-point", record)
		), pointed)
	end

	local function mark_of(record: string?): Mark?
		return if record ~= nil and view.marks ~= nil then view.marks[record] else nil
	end

	-- The face of the agent that changed a record last. It leads to the
	-- step, as the step leads to the record.
	local function with_face(record: string?, piece: heiko.Piece): heiko.Piece
		local mark = mark_of(record)
		if record == nil or mark == nil then
			return piece
		end
		local face = ui.style(
			ui.button(mark.by, action(view, { op = "show_step" :: "show_step", record = record }), key_for("app-face", record)),
			{ variant = "chip", accessible_name = mark.by .. " changed " .. mark.name .. ". Show the step" }
		)
		return kit.row({ piece, face }, "small", "center")
	end

	local function revealed(record: string?): string?
		local shown = view.shown
		if shown == nil or record == nil or shown.record ~= record then return nil end
		return record .. "-" .. tostring(shown.count)
	end

	local draw_piece: (node: Piece, link: ("fills" | "fits")?) -> heiko.Piece

	-- What a new version changes on the page has a line around it.
	local function draw(node: Piece, link: ("fills" | "fits")?): heiko.Piece
		local piece = draw_piece(node, link)
		if not (node :: { changed: boolean? }).changed then return piece end
		return ui.style(ui.stack({ piece }), { surface = "outline" })
	end

	function draw_piece(node: Piece, link: ("fills" | "fits")?): heiko.Piece
		if node.piece == "heading" then
			return kit.heading(node.text)
		elseif node.piece == "title" then
			local words: { heiko.Piece } = { ui.style(ui.text(node.text), { text = "title" }) }
			if node.subtitle and node.subtitle ~= "" then
				table.insert(words, kit.body(node.subtitle, "neutral"))
			end
			local said = ui.style(ui.stack(words), { spacing = "small", grow = if node.face then true else nil })
			return if node.face then kit.row({ face_piece(node.face, "title"), said }, "normal", "center") else said
		elseif node.piece == "open" then
			links += 1
			return ui.style(
				ui.button(node.label, action(view, { op = "open", link = links }), "app-open-" .. links),
				{ variant = button_variant(node.kind), disabled = locked }
			)
		elseif node.piece == "tile" then
			ordinal += 1
			local faces: { heiko.Piece } = {}
			for _, face in node.faces or {} do table.insert(faces, face_piece(face, "title")) end
			local items: { heiko.Piece } = {}
			if #faces > 0 then table.insert(items, kit.row(faces, "small", "center")) end
			table.insert(items, kit.heading(node.label))
			table.insert(items, kit.body(node.text, "neutral"))
			for _, note in node.notes or {} do
				local words = kit.caption(note.text)
				table.insert(items, if note.face then kit.row({ face_piece(note.face), words }, "small", "center") else words)
			end
			local content = kit.card(items, "normal")
			if locked then return content end
			local press = action(view, { op = "press", button = ordinal })
			return ui.press(content, ui.button(node.label, press, "app-button-" .. ordinal))
		elseif node.piece == "item" then
			local words: { heiko.Piece } = { if node.card then kit.heading(node.title) else kit.body(node.title) }
			if node.detail and node.detail ~= "" then table.insert(words, kit.caption(node.detail)) end
			local line: { heiko.Piece } = { ui.style(ui.stack(words), { spacing = "none", grow = true }) }
			if node.face then table.insert(line, 1, face_piece(node.face, if node.card then "heading" else nil)) end
			if node.note and node.note ~= "" then table.insert(line, kit.caption(node.note)) end
			local controls: { heiko.Piece } = {}
			for _, child in node.children or {} do table.insert(controls, draw(child)) end
			local under = compact and #controls > 1
			if #controls > 0 and not under then table.insert(line, kit.row(controls, "small", "center")) end
			local drawn = with_face(node.record, kit.row(line, "normal", "center"))
			local parts = { drawn }
			if under then table.insert(parts, kit.row(controls, "small", "center")) end
			if node.card then
				return pointable(node.record, kit.card(parts, { spacing = "normal", reveal = revealed(node.record) }))
			end
			table.insert(parts, ui.rule())
			return pointable(node.record, ui.style(ui.stack(parts), { spacing = "small", reveal = revealed(node.record) }))
		elseif node.piece == "lanes" then
			return lanes_piece(node, compact)
		elseif node.piece == "text" then
			return kit.body(node.text)
		elseif node.piece == "prose" then
			return ui.prose(node.markdown)
		elseif node.piece == "mono" then
			return kit.mono(node.text)
		elseif node.piece == "code" then
			return ui.code(node.text, node.lang)
		elseif node.piece == "rule" then
			return ui.rule()
		elseif node.piece == "empty" then
			return kit.empty(node.text, nil, {
				surface = "inset",
				align = "center",
				tone = "neutral",
			})
		elseif node.piece == "badge" then
			return ui.badge(node.text, node.hot == true)
		elseif node.piece == "progress" then
			local clamped = math.clamp(math.floor(node.value + 0.5), 0, 100)
			local pct = tostring(clamped) .. "%"
			local has_label = node.label ~= nil and node.label ~= ""
			local label = if has_label then node.label :: string else pct
			local value_text = if has_label then pct else nil
			return kit.bars(label, clamped / 100, {
				value = value_text,
				tone = node.tone or "neutral",
			})
		elseif node.piece == "alert" then
			return kit.alert(node.text, {
				title = node.title,
				tone = node.tone,
			})
		elseif node.piece == "metric" then
			return kit.metric(node.label, node.value, {
				delta = node.delta,
				tone = node.tone,
			})
		elseif node.piece == "details" then
			local rows: { kit.DetailItem } = {}
			for _, detail_row in node.rows do
				table.insert(rows, {
					label = detail_row.label,
					value = draw(detail_row.value),
				})
			end
			return kit.details(rows, { compact = compact })
		elseif node.piece == "board" then
			local col_count = #node.columns
			local side_by_side = not compact and col_count > 1 and width >= col_count * 200
			local cols: { heiko.Piece } = {}
			for _, col in node.columns do
				local header_parts: { heiko.Piece } = { kit.heading(col.title) }
				if col.badge and col.badge ~= "" then
					table.insert(header_parts, kit.caption(col.badge))
				end
				local col_items: { heiko.Piece } = { kit.between(header_parts, "small", "center") }
				if #col.items == 0 then
					table.insert(col_items, kit.caption("Empty", "neutral"))
				else
					for _, item in col.items do
						table.insert(col_items, draw(item))
					end
				end
				table.insert(cols, ui.style(ui.stack(col_items), { spacing = "normal", grow = side_by_side or nil }))
			end
			if side_by_side then
				return kit.row(cols, "large", "start")
			end
			return kit.stack(cols, "large")
		elseif node.piece == "disclosure" then
			disclosure_ordinal += 1
			local idx = disclosure_ordinal
			local toggled = view.disclosures ~= nil and table.find(view.disclosures, idx) ~= nil
			local is_open = (node.open == true) ~= toggled
			local prefix = if is_open then "▾ " else "▸ "
			local toggle_btn = ui.style(
				ui.button(prefix .. node.title, action(view, { op = "toggle_disclosure", index = idx }), "app-disclosure-" .. idx),
				{ variant = "ghost", selected = is_open, disabled = locked }
			)
			if not is_open then
				for _, child in node.children do
					advance_tree(child)
				end
				return toggle_btn
			end
			local body_items: { heiko.Piece } = {}
			for _, child in node.children do
				table.insert(body_items, draw(child))
			end
			if #body_items == 0 then
				return toggle_btn
			end
			return kit.stack({
				toggle_btn,
				kit.card(body_items, { surface = "inset", spacing = "small" }),
			}, "small")
		elseif node.piece == "switch" then
			ordinal += 1
			local idx = ordinal
			local is_on = node.on == true
			local press = action(view, { op = "press", button = idx })
			local control = ui.style(
				ui.button(if is_on then "On" else "Off", press, "app-button-" .. idx),
				{
					variant = "check",
					selected = is_on,
					disabled = locked,
					accessible_name = node.label,
				}
			)
			return kit.setting_row({
				title = node.label,
				description = node.detail,
				control = control,
				compact = compact,
			})
		elseif node.piece == "choice" then
			local current = (if view.choices then view.choices[node.id] else nil) or node.initial or ""
			local is_multi = node.multi == true
			local use_dropdown = node.style == "dropdown" and can_add_overlay(overlays)
			if use_dropdown and overlays ~= nil then
				local anchor_key = "app-choice-trigger-" .. node.id
				local overlay_id = if is_multi
					then "app-choice-" .. node.id
					else "app-choice-" .. node.id .. "-" .. current
				local display = if current ~= "" then current else "Select…"
				local sheet_items: { heiko.Piece } = {
					kit.between({
						kit.heading(node.label or node.id),
						kit.button(
							if is_multi then "Done" else "Close",
							kit.dispatch({ kind = "dismiss_overlay", id = overlay_id }),
							"app-choice-close-" .. node.id,
							"ghost"
						),
					}, "small", "center"),
				}
				for opt_idx, opt in node.options do
					local is_selected = choice_selected(current, opt, is_multi)
					table.insert(
						sheet_items,
						ui.style(
							ui.button(
								opt,
								action(view, { op = "pick_choice", id = node.id, value = opt }),
								"app-choice-" .. node.id .. "-" .. opt_idx
							),
							{
								variant = if is_multi then "check" else "ghost",
								selected = is_selected,
								disabled = locked,
								accessible_name = opt,
							}
						)
					)
				end
				table.insert(overlays, ui.overlay({
					id = overlay_id,
					anchor = anchor_key,
					kind = "sheet",
					label = node.label or node.id,
					content = kit.stack(sheet_items, "small"),
				}))
				local trigger = ui.style(
					ui.button(display .. " ▾", kit.dispatch({ kind = "open_overlay", id = overlay_id }), anchor_key),
					{
						variant = "secondary",
						disabled = locked,
						accessible_name = (node.label or node.id) .. ": " .. display,
					}
				)
				if node.label and node.label ~= "" then
					return kit.stack({ kit.caption(node.label, "neutral"), trigger }, "small")
				end
				return trigger
			end
			local pills: { heiko.Piece } = {}
			for opt_idx, opt in node.options do
				local is_selected = choice_selected(current, opt, is_multi)
				table.insert(
					pills,
					ui.style(
						ui.button(
							opt,
							action(view, { op = "pick_choice", id = node.id, value = opt }),
							"app-choice-" .. node.id .. "-" .. opt_idx
						),
						{
							variant = "pill",
							selected = is_selected,
							disabled = locked,
							accessible_name = opt,
						}
					)
				)
			end
			local rows = kit.chunk_rows(pills, if compact then 3 else 6, "small")
			if node.label and node.label ~= "" then
				table.insert(rows, 1, kit.caption(node.label, "neutral"))
			end
			return kit.stack(rows, "small")
		elseif node.piece == "chart" then
			local max_val = 0
			for _, pt in node.series do
				local magnitude = math.abs(pt.value)
				if magnitude > max_val then
					max_val = magnitude
				end
			end
			local items: { heiko.Piece } = {}
			if node.title and node.title ~= "" then
				table.insert(items, kit.heading(node.title))
			end
			local unit = node.unit or ""
			if node.kind == "columns" then
				table.insert(items, columns_piece(node.series, if string.match(unit, "^%a") then " " .. unit else unit, max_val, format_number))
				return kit.stack(items, "normal")
			end
			for _, pt in node.series do
				local fraction = if max_val > 0 then math.max(0, pt.value) / max_val else 0
				local value_text = format_number(pt.value) .. (if string.match(unit, "^%a") then " " .. unit else unit)
				table.insert(items, kit.bars(pt.label, fraction, {
					value = value_text,
					tone = pt.tone or "info",
				}))
			end
			return kit.card(items, "small")
		elseif node.piece == "timeline" then
			local entries: { heiko.Piece } = {}
			for _, item in node.items do
				local tone: Tone = item.tone or "neutral"
				local title_group = kit.row({
					kit.mono(item.date, "neutral"),
					kit.heading(item.title, if tone == "neutral" then nil else tone),
				}, "small", "center")
				local header: heiko.Piece = title_group
				if item.badge and item.badge ~= "" then
					local badge = ui.badge(item.badge, tone == "bad" or tone == "warn")
					header = if compact
						then kit.stack({ title_group, badge }, "none")
						else kit.between({ title_group, badge }, "small", "center")
				end
				local body_parts: { heiko.Piece } = { with_face(item.record, header) }
				if item.detail and item.detail ~= "" then
					table.insert(body_parts, kit.caption(item.detail, "neutral"))
				end
				for _, child in item.children do
					table.insert(body_parts, draw(child))
				end
				table.insert(entries, pointable(item.record, kit.card(body_parts, {
					surface = "inset", spacing = "small", reveal = revealed(item.record),
				})))
			end
			if #entries == 0 then
				return kit.caption("No events", "neutral")
			end
			return kit.stack(entries, "small")
		elseif node.piece == "drawer" then
			drawer_ordinal += 1
			local idx = drawer_ordinal
			local rendered_children: { heiko.Piece } = {}
			for _, child in node.children do
				table.insert(rendered_children, draw(child))
			end
			if can_add_overlay(overlays) and overlays ~= nil then
				local overlay_id = "app-drawer-" .. idx
				local anchor_key = "app-drawer-trigger-" .. idx
				local close_btn = kit.button(
					"Close",
					kit.dispatch({ kind = "dismiss_overlay", id = overlay_id }),
					"app-drawer-close-" .. idx,
					"ghost"
				)
				local sheet_items: { heiko.Piece } = {
					kit.between({ kit.heading(node.title), close_btn }, "small", "center"),
				}
				for _, child_piece in rendered_children do
					table.insert(sheet_items, child_piece)
				end
				table.insert(overlays, ui.overlay({
					id = overlay_id,
					anchor = anchor_key,
					kind = "sheet",
					label = node.title,
					content = kit.stack(sheet_items, "normal"),
				}))
				return ui.style(
					ui.button(node.trigger, kit.dispatch({ kind = "open_overlay", id = overlay_id }), anchor_key),
					{ variant = button_variant(node.kind), disabled = locked }
				)
			end
			local fallback_items: { heiko.Piece } = { kit.heading(node.title) }
			for _, child_piece in rendered_children do
				table.insert(fallback_items, child_piece)
			end
			return kit.card(fallback_items, "small")
		elseif node.piece == "table" then
			table_ordinal += 1
			local t_idx = table_ordinal
			local t_key = tostring(t_idx)
			local narrow = compact or width < 110 * #node.head
			local filter_raw = if node.searchable and view.table_filters then view.table_filters[t_key] else nil
			local filter_query = if filter_raw and filter_raw ~= "" then string.lower(filter_raw) else nil
			local sort_spec = if node.sortable and view.table_sorts then view.table_sorts[t_key] else nil

			type RenderedRow = {
				original_index: number,
				texts: { string },
				wide: { string | heiko.Piece }?,
				card: heiko.Piece?,
				record: string?,
				reveal: string?,
			}
			local visible: { RenderedRow } = {}

			-- Walk every row in original server order so button/download ordinals
			-- never drift when rows are filtered or sorted.
			for row_idx, cells in node.rows do
				local cell_texts: { string } = {}
				local matched = filter_query == nil
				for _, cell in cells do
					local text = piece_text(cell)
					table.insert(cell_texts, text)
					if not matched and filter_query ~= nil then
						if string.find(string.lower(text), filter_query, 1, true) ~= nil then
							matched = true
						end
					end
				end

				if not matched then
					for _, cell in cells do
						advance_tree(cell)
					end
				else
					local row: { string | heiko.Piece } = {}
					local fields: { heiko.Piece } = {}
					local record = subject(cells[1])
					local key = if node.records then node.records[row_idx] else nil
					local details: { heiko.Piece } = {}
					local columns = math.max(1, math.floor((width - 24) / 104))
					local function flush()
						if #details == 0 then return end
						table.insert(fields, kit.row(details, "small", "start"))
						details = {}
					end
					-- Draw every cell exactly once, in the server's action order.
					for column, cell in cells do
						local piece: heiko.Piece
						if column == 1 and record and cell.piece == "stack" then
							local subtitle = cell.children[2]
							local lines: { heiko.Piece } = { kit.row({ with_face(key, draw(cell.children[1], if mark_of(key) then "fits" else "fills")) }, "none") }
							if subtitle.piece == "text" and subtitle.text ~= "" then
								table.insert(lines, kit.caption(subtitle.text))
							end
							piece = ui.style(ui.stack(lines), { spacing = "none", grow = not narrow })
						else
							piece = draw(cell)
							if column == 1 then piece = with_face(key, piece) end
						end
						if not narrow then
							table.insert(row, piece)
						elseif record and column == 1 then
							table.insert(fields, piece)
						elseif record and (cell.piece == "text" or cell.piece == "badge")
							and #cell.text <= 12 and #node.head[column] <= 14 then
							table.insert(details, ui.style(ui.stack({
								kit.caption(node.head[column]), kit.row({ piece }, "none"),
							}), { grow = true, spacing = "small" }))
							if #details == columns then flush() end
						else
							flush()
							table.insert(fields, kit.between({ kit.caption(node.head[column]), piece }, "small", "center"))
						end
					end
					if narrow then
						flush()
						table.insert(visible, {
							original_index = row_idx,
							texts = cell_texts,
							card = pointable(key, kit.card(fields, { spacing = "normal", reveal = revealed(key) })),
						})
					else
						table.insert(visible, {
							original_index = row_idx,
							texts = cell_texts,
							wide = row,
							record = key,
							reveal = revealed(key),
						})
					end
				end
			end

			if sort_spec ~= nil and sort_spec.column >= 1 and sort_spec.column <= #node.head then
				local col = sort_spec.column
				local desc = sort_spec.desc == true
				table.sort(visible, function(a: RenderedRow, b: RenderedRow): boolean
					local at = a.texts[col] or ""
					local bt = b.texts[col] or ""
					local an = sort_number(at)
					local bn = sort_number(bt)
					if an ~= nil and bn ~= nil then
						if an ~= bn then
							return if desc then an > bn else an < bn
						end
					else
						local al = string.lower(at)
						local bl = string.lower(bt)
						if al ~= bl then
							return if desc then al > bl else al < bl
						end
					end
					return a.original_index < b.original_index
				end)
			end

			local table_body: heiko.Piece
			if narrow then
				local cards: { heiko.Piece } = {}
				if node.sortable and #node.head > 0 then
					local sort_btns: { heiko.Piece } = {}
					for col_idx, col_label in node.head do
						local active = sort_spec ~= nil and sort_spec.column == col_idx
						local suffix = if active then (if sort_spec ~= nil and sort_spec.desc then " ↓" else " ↑") else ""
						table.insert(sort_btns, ui.style(
							ui.button(
								col_label .. suffix,
								action(view, { op = "sort_table", table = t_idx, column = col_idx }),
								"app-table-sort-" .. t_idx .. "-" .. col_idx
							),
							{ variant = "pill", selected = active, disabled = locked }
						))
					end
					for _, sort_row in kit.chunk_rows(sort_btns, 3, "small") do
						table.insert(cards, sort_row)
					end
				end
				if #visible == 0 then
					table.insert(cards, kit.caption(if filter_query then "No matching rows" else "No rows", "neutral"))
				else
					for _, entry in visible do
						if entry.card then
							table.insert(cards, entry.card)
						end
					end
				end
				table_body = kit.stack(cards, "small")
			elseif node.sortable then
				local head_cells: { string | heiko.Piece } = {}
				for col_idx, col_label in node.head do
					local active = sort_spec ~= nil and sort_spec.column == col_idx
					local suffix = if active then (if sort_spec ~= nil and sort_spec.desc then " ↓" else " ↑") else ""
					table.insert(
						head_cells,
						ui.style(
							ui.button(
								col_label .. suffix,
								action(view, { op = "sort_table", table = t_idx, column = col_idx }),
								"app-table-sort-" .. t_idx .. "-" .. col_idx
							),
							{ variant = "ghost", selected = active, disabled = locked }
						)
					)
				end
				local rows: { { string | heiko.Piece } } = {}
				local reveals: { [number]: string } = {}
				local records: { [number]: string } = {}
				for _, entry in visible do
					if entry.wide then
						table.insert(rows, entry.wide)
						if entry.reveal then reveals[#rows] = entry.reveal end
						if entry.record then records[#rows] = entry.record end
					end
				end
				table_body = kit.table(head_cells, rows, {
					reveals = reveals,
					around = function(row: number, line: heiko.Piece): heiko.Piece
						return pointable(records[row], line)
					end,
					empty = if filter_query then "No matching rows" else "No rows",
					empty_tone = "neutral",
				})
			else
				local rows: { { string | heiko.Piece } } = {}
				local reveals: { [number]: string } = {}
				local records: { [number]: string } = {}
				for _, entry in visible do
					if entry.wide then
						table.insert(rows, entry.wide)
						if entry.reveal then reveals[#rows] = entry.reveal end
						if entry.record then records[#rows] = entry.record end
					end
				end
				table_body = kit.table(node.head, rows, {
					reveals = reveals,
					around = function(row: number, line: heiko.Piece): heiko.Piece
						return pointable(records[row], line)
					end,
					empty = if filter_query then "No matching rows" else nil,
				})
			end

			if node.searchable then
				local search_slot = children["native/app-table-search-" .. t_key]
				if search_slot then
					return kit.stack({ search_slot, table_body }, "small")
				end
			end
			return table_body
		elseif node.piece == "input" then
			local slot = assert(children["native/app-field-" .. node.id])
			local field_piece: heiko.Piece = slot
			if (node.prefix and node.prefix ~= "") or (node.suffix and node.suffix ~= "") then
				local parts: { heiko.Piece } = {}
				if node.prefix and node.prefix ~= "" then
					table.insert(parts, kit.caption(node.prefix, "neutral"))
				end
				table.insert(parts, ui.style(ui.stack({ slot }), { grow = true }))
				if node.suffix and node.suffix ~= "" then
					table.insert(parts, kit.caption(node.suffix, "neutral"))
				end
				field_piece = kit.row(parts, "small", "center")
			end
			if node.kind == "date" and (node.placeholder == nil or node.placeholder == "") then
				return kit.stack({ field_piece, kit.caption("YYYY-MM-DD", "neutral") }, "none")
			elseif node.kind == "number" and (node.placeholder == nil or node.placeholder == "")
				and (node.prefix == nil or node.prefix == "") and (node.suffix == nil or node.suffix == "") then
				return kit.stack({ field_piece, kit.caption("Number", "neutral") }, "none")
			end
			return field_piece
		elseif node.piece == "csv" then
			downloads += 1
			local save = action(view, { op = "export", download = downloads })
			return ui.style(ui.button(node.label, save, "app-export-" .. downloads), {
				variant = "secondary",
				disabled = locked,
			})
		elseif node.piece == "button" then
			ordinal += 1
			local idx = ordinal
			local press = action(view, { op = "press", button = idx })
			local variant = button_variant(node.kind)
			local style: heiko.Style = { variant = variant, disabled = locked }
			if link then
				style.grow = link == "fills"
				style.tone = "info"
			end
			local anchor_key = "app-button-" .. idx
			if node.confirm and node.confirm ~= "" and can_add_overlay(overlays) and overlays ~= nil then
				local overlay_id = "app-confirm-" .. idx .. "-" .. view.token
				if not locked then
					table.insert(overlays, ui.overlay({
						id = overlay_id,
						anchor = anchor_key,
						kind = "sheet",
						label = node.label,
						content = kit.stack({
							kit.body(node.confirm),
							kit.action_row({
								ui.style(ui.button("Confirm", press, "app-confirm-ok-" .. idx), {
									variant = "danger",
									disabled = locked,
								}),
								kit.button(
									"Cancel",
									kit.dispatch({ kind = "dismiss_overlay", id = overlay_id }),
									"app-confirm-cancel-" .. idx,
									"secondary"
								),
							}),
						}, "normal"),
					}))
				end
				return ui.style(
					ui.button(node.label, kit.dispatch({ kind = "open_overlay", id = overlay_id }), anchor_key),
					style
				)
			end
			return ui.style(ui.button(node.label, press, anchor_key), style)
		end
		local pieces: { heiko.Piece } = {}
		local record = if node.piece == "card" then node.record else nil
		local horizontal = node.piece == "row" and (not compact or fits_line(node.children, width))
		for _, child in node.children do
			local item = draw(child)
			if #pieces == 0 then item = with_face(record, item) end
			if horizontal and (child.piece == "stack" or child.piece == "card" or child.piece == "input" or child.piece == "metric" or child.piece == "tile") then
				-- Neither native slots nor already styled pieces accept a second style.
				item = ui.style(ui.stack({ item }), { grow = true })
			end
			table.insert(pieces, item)
		end
		if node.piece == "card" then
			return pointable(record, kit.card(pieces, { spacing = "small", reveal = revealed(record) }))
		elseif node.piece == "row" then
			local first, last = node.children[1], node.children[#node.children]
			if first and first.piece == "heading" and last.piece == "row"
				and (#pieces == 2 or (#pieces == 3 and node.children[2].piece == "badge")) then
				local actions = assert(table.remove(pieces))
				local title = kit.row(pieces, "normal", "center")
				return if compact then kit.stack({ title, actions }, "small")
					else kit.between({ title, actions }, "normal", "center")
			end
			local is_metric = true
			for _, child in node.children do is_metric = is_metric and child.piece == "metric" end
			if not horizontal and is_metric then
				for index, item in pieces do pieces[index] = ui.style(ui.stack({ item }), { grow = true }) end
				return kit.stack(kit.chunk_rows(pieces, 2, "small"), "small")
			end
			if horizontal then
				return kit.row(pieces, if compact then "small" else "normal", if first and first.piece == "tile" then "stretch" elseif first and first.piece == "stack" then "start" else "center")
			end
			return kit.stack(pieces, "small")
		end
		return kit.stack(pieces, "normal")
	end

	local heading: { heiko.Piece } = {}
	if phone then
		local err = kit.error_banner(view.error)
		if err then table.insert(heading, err) end
		if view.pending then table.insert(heading, kit.caption("Saving…", "info")) end
	else
		local err = kit.error_banner(view.error)
		if err then table.insert(heading, err) end
	end
	local page_tabs: { heiko.Piece } = {}
	if #view.pages > 1 then
		local pages: { heiko.Piece } = {}
		for index, label in view.pages do
			local select = action(view, { op = "select", page = index })
			table.insert(pages, ui.style(ui.button(label, select, "app-page-" .. index), {
				variant = "tab",
				selected = view.selected == index,
				disabled = locked,
			}))
		end
		page_tabs = kit.chunk_rows(pages, if compact then 3 else 6, "small")
	end
	-- The page's own actions stand in the line of its tabs.
	local actions: { heiko.Piece } = {}
	local contents: { heiko.Piece } = {}
	local parts: { Piece } = if view.body.piece == "stack" then view.body.children else {}
	local first = parts[1]
	if not phone and not compact and first and first.piece == "row" and #first.children > 1 then
		local title, own = first.children[1], first.children[#first.children]
		if title.piece == "heading" and own.piece == "row" then
			local rest: { heiko.Piece } = {}
			local named = title.text == view.title or title.text == view.pages[view.selected]
			for index = if named then 2 else 1, #first.children - 1 do
				table.insert(rest, draw(first.children[index]))
			end
			for _, child in own.children do table.insert(actions, draw(child)) end
			if #rest > 0 then table.insert(contents, kit.row(rest, "small", "center")) end
			for index = 2, #parts do
				table.insert(contents, draw(parts[index]))
			end
			contents = { kit.stack(contents, "normal") }
		end
	end
	local titled = first ~= nil and first.piece == "title" and #page_tabs == 0
	if titled and not phone then
		-- The page says what it is about. Its tab has the name.
		if view.pending then table.insert(actions, 1, kit.caption("Saving…", "info")) end
		local sizes = if tabs.size(window) == "thing" then tabs.sizes(window) else nil
		if sizes then table.insert(actions, sizes) end
		local line = draw(first)
		if #actions > 0 then line = kit.row({ wide(line), kit.row(actions, "small", "start") }, "normal", "start") end
		table.insert(contents, line)
		for index = 2, #parts do table.insert(contents, draw(parts[index])) end
		contents = { kit.stack(contents, "large") }
	end
	if #contents == 0 then contents = { draw(view.body) } end
	local aside: heiko.Piece? = nil
	if view.aside then
		local sections: { heiko.Piece } = {}
		if view.aside.piece == "stack" then
			for _, child in view.aside.children do table.insert(sections, draw(child)) end
		else
			table.insert(sections, draw(view.aside))
		end
		aside = kit.stack(sections, "large")
	end
	if aside and not beside then table.insert(contents, aside) end
	if not phone and not titled then
		if view.pending then table.insert(actions, 1, kit.caption("Saving…", "info")) end
		local sizes = if tabs.size(window) == "thing" then tabs.sizes(window) else nil
		if sizes then table.insert(actions, sizes) end
	end
	if phone then
		table.move(page_tabs, 1, #page_tabs, #heading + 1, heading)
	elseif not titled then
		local pages = if #page_tabs == 0 then kit.heading(view.title)
			elseif #page_tabs == 1 then page_tabs[1]
			else kit.stack(page_tabs, "small")
		local line = if #actions > 0 then kit.between({ pages, kit.row(actions, "small", "center") }, "normal", "center") else pages
		table.insert(heading, 1, line)
	end

	if view.draft_limit then
		table.insert(contents, 1, kit.body(`This app has {view.draft_limit} unsent forms. Save or discard one before editing here. An app update could lose new edits to this form.`))
	end
	if draft then
		table.insert(contents, 1, kit.button("Review unsent text", action(view, { op = "review_draft" }), "app-draft-review", "secondary"))
	end
	if view.confirm then
		table.insert(heading, kit.confirm_row({
			prompt = "Bring back the version of " .. view.title .. " before this one? Your records stay.",
			confirm_label = "Bring it back",
			on_confirm = action(view, { op = "restore" }),
			confirm_key = "app-restore",
			on_cancel = action(view, { op = "cancel" }),
			cancel_key = "app-cancel",
		}))
	end
	local chat: app_chat.View? = window.state.app_chat
	if chat then
		for at, ask in app_chat.asks(chat) do table.insert(contents, at, ask) end
	end
	local about: { heiko.Piece } = {
		kit.caption(if view.changed_by then "This version is by " .. view.changed_by .. "." else "You brought this version back."),
	}
	if view.can_restore and not view.pending and not view.confirm then
		table.insert(about, kit.button("Undo", action(view, { op = "ask_to_restore" }), "app-ask-restore", "ghost"))
	end
	-- The first version of a page that speaks for itself needs no signature.
	if not titled or view.can_restore or not view.changed_by then
		table.insert(contents, kit.row(about, "small", "center"))
	end
	if chat then
		for _, row in app_chat.allowed(chat) do table.insert(contents, row) end
	end
	local body = kit.stack(contents, "large")
	local page = if #heading == 0 then body else ui.with_header(kit.stack(heading, "normal"), body)
	return if aside and beside then ui.split(aside, page, ASIDE, "right") else page
end

return table.freeze({ render = render })
