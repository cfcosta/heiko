local heiko = require("heiko")
local ui = heiko.ui
local KEY = "setup-clones"

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function clone_row(repo: any): heiko.Piece
	local state = repo.state
	local row: {heiko.Piece} = {
		ui.style(ui.text(repo.name), {text = "body"}),
	}
	if state.kind == "failed" then
		table.insert(row, ui.style(ui.text(state.message), {text = "caption", tone = "bad"}))
		table.insert(row, ui.button("Retry clone", dispatch({kind = "setup_ready_retry", row = repo.id}), "retry"))
	elseif state.kind == "progress" then
		local label = if type(state.detail) == "string" and #state.detail > 0 then state.detail else string.format("%d%%", state.percent)
		table.insert(row, ui.style(ui.text(label), {text = "caption", tone = "info"}))
	else
		table.insert(row, ui.style(ui.text("Cloned"), {text = "caption", tone = "good"}))
	end
	return ui.style(ui.row(row), {spacing = "normal"})
end

local function render(ready: any, viewport: heiko.VirtualViewport?, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local title: {heiko.Piece} = {
		ui.style(ui.text("Start your first run"), {text = "heading"}),
	}
	local details: {heiko.Piece} = {}
	local prompt = children["native/setup-first-task"]
	if prompt then table.insert(details, prompt) end
	table.insert(details, ui.style(ui.text("with " .. ready.model), {text = "caption"}))
	if type(ready.waiting) == "string" and #ready.waiting > 0 then
		table.insert(details, ui.style(ui.text(ready.waiting), {text = "caption"}))
	end
	local start = ui.style(ui.button("Start run", dispatch({kind = "setup_ready_start"}), "first-run"), {disabled = not ready.can_start})
	local skip = ui.button("Skip to app", dispatch({kind = "setup_ready_skip"}), "skip")
	table.insert(details, ui.style(ui.row({start, skip}), {spacing = "normal"}))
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
	return ui.with_header(ui.stack(title), ui.with_footer(area, ui.stack(details)))
end

return table.freeze({render = render})
