--!strict
-- What a run changed in its repository, beside its session (ADR 0093).

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local vcs_cards = require("./vcs-cards")
local tabs = require("./tabs")

type Page = "changes" | "checks"
type Change = {
	run: string, page: Page, loading: boolean, error: string?, uncommitted: boolean,
	added: number, removed: number, files: { vcs_cards.VcsFileRow }, more_files: number,
}
type Test = { name: string, time: string?, detail: { string } }
type Check = {
	call_id: string, command: string, running: boolean, took: string?, passed: number, failed: number,
	failed_tests: { Test }, passed_tests: { Test },
}
type Review = {
	run: string, stage: string, stage_key: string, review_label: string?, error: string?, blockers: { string },
	editable: boolean, has_link: boolean,
	change: { name: string, branch: string, base: string?, title: string, body: string }?,
	forge_checks: { outcome: string, on_short: string }?,
	actions: { { key: string, label: string, version: string } },
}

local STAGE_TONES: { [string]: kit.Tone } = {
	ready = "good", merged = "good", bookmarked = "good", failed = "bad", closed = "bad",
	writing = "info", opening = "info", merging = "info", updating = "info",
}

local FORGE_TONES: { [string]: kit.Tone } = { passed = "good", failed = "bad", running = "info" }

local function page_tab(change: Change, page: Page, label: string, badge: string?): heiko.Piece
	local show = { kind = "run_change_show", run = change.run, page = page }
	return ui.style(ui.button(label, show, "change-page-" .. page), {
		variant = "tab", selected = change.page == page, badge = badge,
	})
end

local function header(change: Change, review: Review?, checks: { Check }, compact: boolean, sizes: heiko.Piece?): heiko.Piece
	local count = #change.files + change.more_files
	local failed = checks[1] ~= nil and checks[1].failed > 0
	local left = {
		page_tab(change, "changes", "Changes", if count > 0 then tostring(count) else nil),
		page_tab(change, "checks", "Checks", if failed then tostring(checks[1].failed) .. " failed" else nil),
	}
	local right: { heiko.Piece } = {}
	if review then
		if review.has_link then
			table.insert(right, kit.button("Open on GitHub", kit.dispatch({ kind = "review_open_link", run = review.run }), "review-open-link", "ghost"))
		end
		for _, action in review.actions do
			local secondary = action.key == "review-draft-write" and #review.actions > 1
			table.insert(right, kit.button(
				action.label,
				kit.dispatch({ kind = "review_submit", run = review.run, version = action.version }),
				action.key,
				if secondary then "secondary" else "primary"
			))
		end
	end
	local pages = kit.row(left, "none", "center")
	local stage = if review then kit.caption(review.stage, STAGE_TONES[review.stage_key]) else kit.caption("")
	if compact then
		local top = kit.between({ pages, stage }, "normal", "center")
		return if #right > 0 then kit.stack({ top, kit.action_row(right) }, "small") else top
	end
	table.insert(right, 1, stage)
	if sizes then table.insert(right, sizes) end
	return kit.between({ pages, kit.action_row(right) }, "normal", "center")
end

-- The pull request, or the draft of one. Nothing for a change that has
-- neither, as the header already offers to prepare it.
local function review_block(review: Review, children: heiko.RootChildren): heiko.Piece?
	local items: { heiko.Piece } = {}
	if review.error then
		table.insert(items, kit.body(review.error, "bad"))
	end
	local change = review.change
	if change then
		local branch = if change.base then change.branch .. " → " .. change.base else change.branch
		local about = { kit.mono(branch) }
		if review.review_label then
			table.insert(about, kit.caption(review.review_label))
		end
		if review.editable then
			table.insert(items, children["pr-title"])
			table.insert(items, children["pr-body"])
		else
			table.insert(items, kit.heading(change.title))
			if #change.body > 0 then
				table.insert(items, ui.prose(change.body))
			end
		end
		table.insert(items, kit.row(about, "normal", "center"))
	end
	for _, blocker in review.blockers do
		table.insert(items, kit.caption(blocker))
	end
	return if #items > 0 then kit.stack(items, "small") else nil
end

local function changes(change: Change, review: Review?, compact: boolean, children: heiko.RootChildren): heiko.Piece
	local items: { heiko.Piece } = {}
	local block = if review then review_block(review, children) else nil
	if block then
		table.insert(items, block)
		table.insert(items, ui.rule())
	end
	if change.error then
		table.insert(items, kit.body(change.error, "bad"))
	elseif #change.files == 0 then
		table.insert(items, kit.caption(if change.loading then "Reading the changes…" else "No changes yet."))
	end
	for _, file in change.files do
		local toggle = { kind = "run_change_toggle_file", run = change.run, file_id = file.file_id }
		table.insert(items, vcs_cards.render_file(file, toggle, compact, children))
	end
	if change.more_files > 0 then
		table.insert(items, kit.caption(string.format("+ %d more files", change.more_files)))
	end
	return kit.stack(items, "normal")
end

local function test_row(test: Test, passed: boolean): heiko.Piece
	local line = kit.row({
		ui.style(ui.text(test.name), { text = "body", mark = if passed then "done" else "failed", grow = true }),
		kit.caption((string.gsub(test.time or "", "(%d)(m?s)$", "%1 %2"))),
	}, "small", "center")
	if #test.detail == 0 then return line end
	return kit.stack({ line, ui.code(table.concat(test.detail, "\n")) }, "small")
end

local function number(value: number, label: string, tone: kit.Tone?): heiko.Piece
	return ui.style(ui.stack({ ui.style(ui.text(tostring(value)), { text = "figure", tone = tone }), kit.caption(label) }), { spacing = "none", grow = true })
end

-- The last run of the tests lists all it knows, an earlier one its failures.
local function check_block(check: Check, last: boolean): heiko.Piece
	local state = if check.running then "Running" else check.took or ""
	local items: { heiko.Piece } = {
		kit.between({ kit.grow(kit.mono(check.command)), kit.caption(state, if check.running then "info" else nil) }, "small", "center"),
		kit.row({
			number(check.passed + check.failed, "Tests"),
			number(check.passed, "Passed"),
			number(check.failed, "Failed", if check.failed > 0 then "bad" else nil),
		}, "normal"),
	}
	for _, test in check.failed_tests do
		table.insert(items, ui.rule())
		table.insert(items, test_row(test, false))
	end
	local listed = if last then check.passed_tests else {}
	for _, test in listed do
		table.insert(items, ui.rule())
		table.insert(items, test_row(test, true))
	end
	local rest = check.passed - #listed
	if rest > 0 and #listed > 0 then
		table.insert(items, kit.caption(string.format("+ %d more passed", rest)))
	end
	return kit.stack(items, "small")
end

local function checks_page(checks: { Check }, review: Review?): heiko.Piece
	local items: { heiko.Piece } = {}
	local forge = if review then review.forge_checks else nil
	if forge then
		table.insert(items, kit.between({
			kit.body("Checks on GitHub"),
			kit.row({ kit.mono(forge.on_short), kit.caption(forge.outcome, FORGE_TONES[forge.outcome]) }, "small", "center"),
		}, "small", "center"))
	end
	for index, check in checks do
		if index > 1 or forge then
			table.insert(items, ui.rule())
		end
		table.insert(items, check_block(check, index == 1))
	end
	if #items == 0 then
		return kit.caption("No tests have run yet.")
	end
	return kit.stack(items, "large")
end

local function render(window: heiko.Window, children: heiko.RootChildren): heiko.Piece
	local state = window.state
	local review: Review? = state.review_status
	local read: Change? = state.run_change
	if not read and not review then
		return kit.caption("This session has no repository.")
	end
	-- A pull request shows also where the plugin that reads the repository
	-- is off.
	local change: Change = read or {
		run = if review then review.run else "", page = "changes", loading = false, uncommitted = false,
		added = 0, removed = 0, files = {}, more_files = 0,
	}
	local ran = state.run_checks
	local checks: { Check } = if ran then ran.checks else {}
	local compact = window.viewport.width < 720
	local body = if change.page == "checks"
		then checks_page(checks, review)
		else changes(change, review, compact, children)
	return ui.with_header(header(change, review, checks, compact, if tabs.size(window) == "thing" then tabs.sizes(window) else nil), body)
end

return table.freeze({ render = render })
