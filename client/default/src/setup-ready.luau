local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui
local KEY = "setup-clones"

local function clone_row(repo: any): heiko.Piece
	local state = repo.state
	local row: {heiko.Piece} = {
		kit.body(repo.name),
	}
	if state.kind == "failed" then
		table.insert(row, kit.caption(state.message, "bad"))
		table.insert(row, ui.button("Retry clone", kit.dispatch({kind = "setup_ready_retry", row = repo.id}), "retry"))
	elseif state.kind == "progress" then
		local label = if type(state.detail) == "string" and #state.detail > 0 then state.detail else string.format("%d%%", state.percent)
		table.insert(row, kit.caption(label, "info"))
	else
		table.insert(row, kit.caption("Cloned", "good"))
	end
	return kit.row(row, "normal")
end

local function render(ready: any, viewport: heiko.VirtualViewport?): heiko.Piece
	local title = kit.heading("Repository setup")
	local skip = ui.button("Skip to app", kit.dispatch({kind = "setup_ready_skip"}), "skip")
	local source: heiko.VirtualSource = {
		key = KEY,
		count = ready.count,
		revision = ready.clone_revision,
		row_height = 68,
		locate = function(anchor: string): number?
			for i, repo in ready.clones do
				if repo.id == anchor then
					return ready.start + i - 1
				end
			end
			return nil
		end,
		read_rows = function(start, length)
			local rows: {heiko.VirtualRow} = {}
			for index = start, start + length - 1 do
				local repo = ready.clones[index - ready.start + 1]
				table.insert(rows, {id = repo.id, content = clone_row(repo)})
			end
			return {revision = ready.clone_revision, rows = rows}
		end,
	}
	local area = if ready.count > 0 then ui.virtual_list(source, viewport) else ui.text("")
	return ui.with_header(title, ui.with_footer(area, skip))
end

return table.freeze({render = render})
