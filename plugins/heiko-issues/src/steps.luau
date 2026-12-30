--!strict
-- Spine step formatters and run-note folding helpers for heiko-issues.

local heiko = require("@heiko")
local graph = require("./graph")
local ui: any = heiko.ui

local M = {}

-- A change's step: the issue's title, what the call did, and an undo.
function M.change_step(input: { result: { [string]: any } }): { [string]: any }
	local result = input.result
	return {
		subject = if result.issue then result.issue.title else result.line,
		receipt = { ui.receipt.measure(result.line or "") },
		action = if result.undo then ui.button("undo", "undo", result.undo, "ghost", nil, "small") else nil,
	}
end

-- The run's note of the issue `id`, if it has one.
function M.note_of(model: { notes: { any }? }, id: string): any?
	for _, note in ipairs(model.notes or {}) do
		if note.id == id then
			return note
		end
	end
	return nil
end

-- Folds the call going on into the note of `issue`, when the run has one.
function M.fold(model: { notes: { any }? }, env: { run: { call: any } }, issue: { id: string, title: string }, said: string?, undo: any?): any?
	local note = M.note_of(model, issue.id)
	if not note then
		return nil
	end
	note.title = issue.title
	if said and note.said[#note.said] ~= said then
		table.insert(note.said, said)
	end
	if undo then
		note.undo = undo
	end
	table.insert(note.calls, env.run.call)
	return note
end

local function note_calls(note: any, calls: { [any]: any }): ()
	local undone = note.said[#note.said] == "undone"
	for at, call in ipairs(note.calls) do
		local last = at == #note.calls
		calls[call] = {
			receipt = { ui.receipt.measure(if last and undone then note.id .. " · undone" else note.id) },
			-- Only the last call keeps an undo.
			action = if last and note.undo then ui.button("undo", "undo", note.undo, "ghost", nil, "small") else false,
		}
	end
end

-- How the run's calls draw where issues has something to say.
function M.folded(model: { notes: { any }? }): { [any]: any }?
	local calls: { [any]: any }? = nil
	for _, note in ipairs(model.notes or {}) do
		local map: { [any]: any } = calls or {}
		calls = map
		note_calls(note, map)
	end
	return calls
end

-- A read's step: how many issues it found, and them.
function M.read_step(input: { result: { [string]: any } }): { [string]: any }
	local result = input.result
	local found = result.issues or result.ready or result.blocked or {}
	if result.issue and not result.line then
		found = { result.issue }
	end
	if #found == 0 then
		return { receipt = { ui.receipt.measure("no issues") } }
	end
	local rows: { { string } } = {}
	for _, issue in ipairs(found) do
		table.insert(rows, { issue.id, issue.priority or "", issue.title, graph.TITLES[issue.column] or "" })
	end
	return {
		receipt = { ui.receipt.count(#found, "issue") },
		body = ui.form.tree(ui.table({ "Id", "P", "Title", "Column" }, rows), { folds = true }),
	}
end

-- `text` as a move's title: on one line, cut short.
function M.headline(text: string): string
	return heiko.text.cut(heiko.text.one_line(text), 120)
end

return M
