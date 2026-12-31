--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui
local KEY = "setup-clones"

type Clone = { id: string, name: string, state: { kind: "fetching" | "failed" | "ready" } }
export type Ready = {
	count: number, clone_revision: string, start: number, clones: { Clone },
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

local function render(ready: Ready, viewport: heiko.VirtualViewport?, compact: boolean): heiko.Piece
	local title = kit.heading("Cloning repositories")
	local skip = kit.button("Back to repositories", kit.dispatch({kind = "setup_ready_skip"}), "skip", "ghost")
	local area = kit.virtual_list({
		key = KEY,
		count = ready.count,
		revision = ready.clone_revision,
		row_height = 44,
		rows = ready.clones,
		start = ready.start,
		viewport = viewport,
		id = kit.row_id,
		render_row = clone_row,
	})
	if compact then
		return ui.with_footer(area, kit.action_row({ skip }))
	end
	return ui.with_header(kit.between({ title, skip }, "normal", "center"), area)
end

return table.freeze({render = render})
