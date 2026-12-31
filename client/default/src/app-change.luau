--!strict
-- A change to an app that an agent proposed, in the app's own tab
-- (ADR 0093).

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local vcs_cards = require("./vcs-cards")

type Side = "now" | "new" | "code" | "tests"
type File = {
	path: string, kind: vcs_cards.VcsChangeKind, added: number, removed: number, open: boolean, slot: string?,
}
type Test = { name: string, file: string, passed: boolean, millis: number? }
export type Change = {
	side: Side, key: string, from: string, summary: string, outdated: boolean, reading: boolean,
	deciding: boolean, has_step: boolean, ready: boolean, shown: boolean, tried: boolean?, error: string?, failed: string?,
	others: { { key: string, from: string } }?, files: { File }?, tests: { Test }?,
}
export type Request =
	{ op: "show_change", side: Side, key: string }
	| { op: "publish_change" }
	| { op: "dismiss_change" }
	| { op: "update_change" }
	| { op: "show_proposal" }
	| { op: "toggle_file", path: string }
type Act = (Request) -> heiko.Action

local SIDES: { { side: Side, label: string } } = {
	{ side = "now", label = "Now" }, { side = "new", label = "New" },
	{ side = "code", label = "Code" }, { side = "tests", label = "Tests" },
}

local function controls(change: Change, act: Act, compact: boolean): heiko.Piece
	local sides: { heiko.Piece } = {}
	for _, item in SIDES do
		local show: Request = { op = "show_change", side = item.side, key = change.key }
		table.insert(sides, ui.style(ui.button(item.label, act(show), "app-side-" .. item.side), {
			variant = "segment", selected = change.side == item.side,
		}))
	end
	local switch = ui.style(ui.row(sides), { surface = "segmented", spacing = "none" })
	local dismiss = ui.style(ui.button("Dismiss", act({ op = "dismiss_change" }), "app-change-dismiss"),
		{ variant = "ghost", disabled = change.deciding })
	local publish = ui.style(ui.button("Publish", act({ op = "publish_change" }), "app-change-publish"),
		{ variant = "primary", disabled = change.side == "now" or change.deciding or not change.ready })
	if change.side == "now" then
		return kit.action_row({ switch, publish }, "normal")
	elseif compact then
		return kit.stack({ switch, kit.action_row({ publish, dismiss }) }, "small")
	end
	return kit.action_row({ dismiss, switch, publish }, "normal")
end

-- Whose change it is, and what keeps it from being published.
local function about(change: Change, act: Act, owner: string, title: string): heiko.Piece?
	if change.side == "now" then return nil end
	local lines: { heiko.Piece } = {}
	local others = change.others
	if others then
		local names: { heiko.Piece } = {}
		for _, other in others do
			local show: Request = { op = "show_change", side = change.side, key = other.key }
			table.insert(names, ui.style(ui.button(other.from, act(show), "app-change-" .. other.key), {
				variant = "pill", selected = other.key == change.key, disabled = change.deciding,
			}))
		end
		for _, line in kit.chunk_rows(names, 4, "small") do
			table.insert(lines, line)
		end
	end
	if change.error then
		table.insert(lines, kit.alert(change.error, { tone = "bad" }))
	end
	if change.tried and not change.outdated then
		table.insert(lines, kit.caption("Publish this version to use its buttons.", "info"))
	end
	if change.outdated then
		local ask = kit.button("Ask " .. owner .. " to update it", act({ op = "update_change" }), "app-change-update", "secondary")
		table.insert(lines, kit.between({ kit.body(title .. " changed after this was proposed."), ask }, "normal", "center"))
	end
	return if #lines > 0 then kit.stack(lines, "small") else nil
end

local function code(change: Change, files: { File }, act: Act, compact: boolean, alone: boolean, children: heiko.RootChildren): heiko.Piece
	local by = kit.caption("Proposed by " .. change.from)
	local header = if change.has_step and alone
		then kit.between({ by, kit.button("Show session", act({ op = "show_proposal" }), "app-change-session", "ghost") }, "small", "center")
		else by
	local items = { header, ui.prose(change.summary), ui.rule() }
	for _, file in files do
		table.insert(items, vcs_cards.render_file({
			file_id = file.path, path = file.path, kind = file.kind, added = file.added, removed = file.removed,
			conflicted = false, binary = false, expanded = file.open, diff_slot = file.slot,
			empty_note = if file.slot then nil else "This file is too large to show here.",
		}, act({ op = "toggle_file", path = file.path }) :: any, compact, children))
	end
	return kit.stack(items, "normal")
end

local function tests(list: { Test }): heiko.Piece
	if #list == 0 then return kit.caption("This change has no tests.") end
	local passed = 0
	local rows: { heiko.Piece } = {}
	for _, test in list do
		if test.passed then passed += 1 end
		local took = if test.millis then string.format("%d ms", test.millis) else ""
		table.insert(rows, kit.row({
			ui.style(ui.text(test.name), { text = "body", mark = if test.passed then "done" else "failed", grow = true }),
			kit.caption(took),
		}, "small", "center"))
	end
	local summary = string.format("%d of %d tests passed", passed, #list)
	table.insert(rows, 1, kit.caption(summary, if passed == #list then "good" else "bad"))
	return kit.stack(rows, "small")
end

-- The code, the tests or why there is nothing to draw. Nil while the app
-- itself shows. `alone` says that the session does not show beside it.
local function body(change: Change, act: Act, compact: boolean, alone: boolean, children: heiko.RootChildren): heiko.Piece?
	if change.side == "now" then return nil end
	if change.reading then return kit.caption("Reading the change…") end
	if change.side == "code" and change.files then
		return code(change, change.files, act, compact, alone, children)
	end
	if change.failed then
		return kit.alert(change.failed, { title = "The new version cannot show your records", tone = "bad" })
	end
	if change.side == "tests" and change.tests then
		return tests(change.tests)
	end
	return if change.shown then nil else kit.stack({}, "none")
end

return table.freeze({ controls = controls, about = about, body = body })
