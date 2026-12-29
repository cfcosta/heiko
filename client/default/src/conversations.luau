--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Row = { id: string, title: string, subtitle: string, status: kit.RunWord }
type Conversations = { revision: string, anchor_index: number?, rows: { Row } }

local function render(page: Conversations, window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local body = kit.virtual_list({
		key = "conversations",
		count = #page.rows,
		revision = page.revision,
		row_height = 68,
		start = 0,
		rows = page.rows,
		anchor_index = page.anchor_index,
		id = kit.row_id,
		viewport = window.virtual_lists["conversations"],
		empty = ui.style(ui.text("No conversations yet"), { tone = "neutral" }),
		render_row = function(row: Row, index: number)
			local open = ui.style(
				ui.button(row.title, kit.dispatch({ kind = "conversation_open", run = row.id }), "open"),
				{ variant = "ghost", selected = index == page.anchor_index, mark = row.status, grow = true }
			)
			return kit.stack({
				kit.row({ open }, "none"),
				kit.row({
					kit.caption(row.subtitle),
					kit.caption(kit.run_label(row.status), kit.run_tone(row.status)),
				}, "small"),
			}, "none")
		end,
	})
	return ui.with_header(kit.heading("Conversations"), body)
end

return table.freeze({ render = render })
