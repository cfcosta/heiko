--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

type Row = {
	id: string,
	title: string,
	subtitle: string,
	status: kit.RunWord,
	model: string?,
	timestamp: string?,
}
type Conversations = { revision: string, anchor_index: number?, rows: { Row } }

local function render(page: Conversations, window: heiko.Window, _nav: heiko.Navigation): heiko.Piece
	local compact = window.viewport.width < 720
	local body = kit.virtual_list({
		key = "conversations",
		count = #page.rows,
		revision = page.revision,
		row_height = if compact then 72 else 40,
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
			local model = kit.non_empty(row.model)
			local about = if model then row.subtitle .. " · " .. model else row.subtitle
			local when = kit.non_empty(row.timestamp)
			if compact then
				local first: { heiko.Piece } = { open }
				if when then
					table.insert(first, kit.caption(when))
				end
				return kit.stack({ kit.row(first, "small", "center"), kit.caption(about) }, "none")
			end
			return kit.row({
				open,
				kit.caption(about),
				ui.style(ui.row({ kit.caption(when or "") }), { justify = "end", grow = true, max_width = 120 }),
			}, "normal", "center")
		end,
	})
	return ui.with_header(kit.heading("Conversations"), body)
end

return table.freeze({ render = render })
