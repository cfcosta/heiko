--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

export type Kind =
	{ kind: "app", agent: string, working: boolean }
	| { kind: "agent", working: boolean }
	| { kind: "link", icon: string }
	| { kind: "run", status: kit.RunWord }

type Row = {
	id: string, label: string, selected: boolean, detail: string?, proposed: boolean?, kind: Kind,
}

export type View = { revision: string, groups: { { Row } }, footer: { Row } }

local function face(name: string, working: boolean): string
	return (if working then "face-working:" else "face:") .. name
end

-- What stands before the name of an app, an agent, a run or a place.
local function marked(style: heiko.Style, name: string, kind: Kind): heiko.Style
	if kind.kind == "app" then
		style.mark = "app:" .. name
	elseif kind.kind == "agent" then
		style.mark = face(name, kind.working)
	elseif kind.kind == "run" then
		style.mark = kind.status
	else
		style.icon = kind.icon
	end
	return style
end

-- The page of places on a phone and the drawer over it list the same rows.
local function open(entry: Row, style: heiko.Style, list: string?): heiko.Piece
	style.selected = entry.selected
	return ui.style(ui.button(entry.label, { kind = "sidebar_open", row = entry.id }, (list or "") .. entry.id), style)
end

-- "8 memories" beside "Memory" says it twice.
local function count(detail: string?): string?
	return if detail then string.match(detail, "^%d+") or kit.non_empty(detail) else nil
end

local function row_piece(entry: Row, list: string?, variant: "ghost"?): heiko.Piece
	local style: heiko.Style = marked({ grow = true, variant = variant, badge = count(entry.detail) }, entry.label, entry.kind)
	local pieces = { open(entry, style, list) }
	if entry.proposed then
		table.insert(pieces, ui.style(ui.text(""), { mark = "proposed" }))
	end
	if entry.kind.kind == "app" then
		table.insert(pieces, ui.style(ui.text(""), { mark = face(entry.kind.agent, entry.kind.working) }))
	end
	return kit.row(pieces, "small", "center")
end

local function rows(sidebar: View, list: string?, variant: "ghost"?): heiko.Piece
	local groups: { heiko.Piece } = {}
	for _, group in sidebar.groups do
		local entries: { heiko.Piece } = {}
		for _, entry in group do
			table.insert(entries, row_piece(entry, list, variant))
		end
		table.insert(groups, kit.stack(entries, "none"))
	end
	return kit.stack(groups, "large")
end

local function icon(name: string, glyph: string, row: string): heiko.Piece
	return ui.style(ui.button("", { kind = "sidebar_open", row = row }, row), {
		variant = "icon", icon = glyph, accessible_name = name,
	})
end

local function render(sidebar: View, children: heiko.RootChildren): heiko.Piece
	local buttons = kit.row({ icon("Search", "search", "btn-search"), icon("Message your agent", "pencil", "btn-chat") }, "none")
	local brand = children["native/sidebar-brand"]
	local footer: { heiko.Piece } = {}
	for _, entry in sidebar.footer do
		table.insert(footer, open(entry, marked({ variant = "icon", accessible_name = entry.label }, entry.label, entry.kind)))
	end
	return ui.with_header(
		if brand then kit.between({ brand, buttons }) else buttons,
		ui.with_footer(rows(sidebar), ui.style(ui.row(footer), { justify = "spread", align = "center" }))
	)
end

return table.freeze({ render = render, rows = rows, face = face, marked = marked })
