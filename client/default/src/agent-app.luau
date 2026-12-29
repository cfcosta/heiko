--!strict
-- An app describes the page. Only this renderer can make client actions.
local heiko = require("@heiko")
local ui = heiko.ui
local team = require("./agent-team")
local kit = require("./ui-kit")

type Piece = { piece: "stack" | "row" | "card", children: { Piece } }
	| { piece: "heading" | "text" | "mono", text: string }
	| { piece: "badge", text: string, hot: boolean }
	| { piece: "table", head: { string }, rows: { { Piece } } }
	| { piece: "input", id: string }
	| { piece: "csv", label: string }
	| { piece: "button", label: string, kind: "primary" | "plain" | "ghost" }

type View = {
	title: string,
	agent: string,
	pages: { string },
	selected: number,
	token: string,
	body: Piece,
	can_restore: boolean,
	confirm: boolean?,
	pending: boolean?,
	error: string?,
}

local function action(view: View, request: { [string]: any }): heiko.Action
	return { kind = "agent_app", token = view.token, action = request }
end

local function render(
	view: View,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: { [string]: heiko.Piece }
): heiko.Piece
	local width = window.viewport.width - team.width(window)
    local phone = window.state.phone_navigation ~= nil
    local compact = width - (if phone then 0 else 280) < 540
	local locked = view.pending == true or view.confirm == true
	local ordinal, downloads = 0, 0
	local function draw(node: Piece): heiko.Piece
		if node.piece == "heading" then
			return kit.heading(node.text)
		elseif node.piece == "text" then
			return kit.body(node.text)
		elseif node.piece == "mono" then
			return kit.mono(node.text)
		elseif node.piece == "badge" then
			return ui.badge(node.text, node.hot)
		elseif node.piece == "table" then
			local cards: { heiko.Piece } = {}
			local rows: { { string | heiko.Piece } } = {}
			local narrow = compact or width - (if phone then 40 else 300) < 110 * #node.head
			for _, cells in node.rows do
				local row: { string | heiko.Piece } = {}
				local fields: { heiko.Piece } = {}
				for column, cell in cells do
					local piece = draw(cell)
					if narrow then
						table.insert(fields, kit.between({ kit.caption(node.head[column]), piece }, "small", "center"))
					else
						table.insert(row, piece)
					end
				end
				if narrow then table.insert(cards, kit.card(fields, "small")) else table.insert(rows, row) end
			end
			return if narrow then kit.stack(cards, "small") else kit.table(node.head, rows)
		elseif node.piece == "input" then
			return assert(children["native/app-field-" .. node.id])
		elseif node.piece == "csv" then
			downloads += 1
			local save = action(view, { op = "export", download = downloads })
			return ui.style(ui.button(node.label, save, "app-export-" .. downloads), {
				variant = "secondary",
				disabled = locked,
			})
		elseif node.piece == "button" then
			ordinal += 1
			local press = action(view, { op = "press", button = ordinal })
			local variant = if node.kind == "plain" then "secondary" else node.kind
			return ui.style(ui.button(node.label, press, "app-button-" .. ordinal), {
				variant = variant,
				disabled = locked,
			})
		end
		local pieces: { heiko.Piece } = {}
		for _, child in node.children do
			local item = draw(child)
			if node.piece == "row" and not compact and (child.piece == "stack" or child.piece == "card" or child.piece == "input") then
                -- Slots have native sizing. Grow a layout around them.
                if child.piece == "input" then item=ui.stack({item}) end
				item = ui.style(item, { grow = true })
			end
			table.insert(pieces, item)
		end
		if node.piece == "card" then
			return kit.card(pieces, "small")
		elseif node.piece == "row" and not compact then
			return kit.row(pieces, "normal", "center")
		end
		return kit.stack(pieces, if node.piece == "row" then "small" else "normal")
	end

    local heading: { heiko.Piece } = {}
    if phone then
        local err = kit.error_banner(view.error)
        if err then table.insert(heading, err) end
        if view.pending then table.insert(heading, kit.caption("Saving…", "info")) end
    else
        table.insert(heading,kit.page_header({
            title = view.title,
            title_text = "title",
            breadcrumbs = { kit.caption(view.agent, "neutral") },
            badges = if view.pending then { ui.badge("Saving…", false) } else nil,
            error = view.error,
        }))
    end
	if #view.pages > 1 then
		local tabs: { heiko.Piece } = {}
		for index, label in view.pages do
			local select = action(view, { op = "select", page = index })
			table.insert(tabs, ui.style(ui.button(label, select, "app-page-" .. index), {
				variant = "tab",
				selected = view.selected == index,
				disabled = locked,
			}))
		end
		for _, row in kit.chunk_rows(tabs, if compact then 3 else 6, "small") do
			table.insert(heading, row)
		end
	end

	local contents = { draw(view.body) }
	if view.confirm then
		table.insert(heading, kit.confirm_row({
			prompt = "Restore the previous version of " .. view.title .. "? Your current records will stay.",
			confirm_label = "Restore",
			on_confirm = action(view, { op = "restore" }),
			confirm_key = "app-restore",
			on_cancel = action(view, { op = "cancel" }),
			cancel_key = "app-cancel",
		}))
	elseif view.can_restore and not view.pending then
		table.insert(contents, kit.button("Restore previous version", action(view, { op = "ask_to_restore" }), "app-ask-restore", "ghost"))
	end
	local body=kit.stack(contents, "large")
    return if #heading == 0 then body else ui.with_header(kit.stack(heading, "normal"), body)
end

return table.freeze({ render = render })
