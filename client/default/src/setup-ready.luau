--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui
local KEY = "setup-clones"

type Clone = { id: string, name: string, state: { kind: "fetching" | "failed" | "ready" } }
export type Ready = {
	exit_label: string, count: number, clone_revision: string, start: number, clones: { Clone },
}

local function clone_row(repo: Clone): heiko.Piece
	local state = repo.state
	local row: {heiko.Piece} = {
		kit.body(repo.name),
	}
	if state.kind == "failed" then
		table.insert(row, kit.caption("Clone failed", "bad"))
		table.insert(row, ui.button("Retry clone", kit.dispatch({kind = "setup_ready_retry", row = repo.id}), "retry"))
	elseif state.kind == "fetching" then
		table.insert(row, kit.caption("Fetching…", "info"))
	else
		table.insert(row, kit.caption("Cloned", "good"))
	end
	return kit.row(row, "normal")
end

local function render(ready: Ready, viewport: heiko.VirtualViewport?): heiko.Piece
	local title = kit.heading("Repository setup")
	local skip = ui.button(ready.exit_label, kit.dispatch({kind = "setup_ready_skip"}), "skip")
	local area = kit.virtual_list({
		key = KEY,
		count = ready.count,
		revision = ready.clone_revision,
		row_height = 68,
		rows = ready.clones,
		start = ready.start,
		viewport = viewport,
		id = kit.row_id,
		render_row = clone_row,
	})
	return ui.with_header(title, ui.with_footer(area, skip))
end

return table.freeze({render = render})
