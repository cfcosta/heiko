--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local chunk_rows = kit.chunk_rows

type Validation = {
	kind: string, outcome: string, on_short: string,
	freshness: { kind: "current" | "unknown" } | { kind: "stale", now_short: string },
}
type Review = {
	run: string, title: string, stage: string, stage_key: string, step: number, steps: { string },
	review_label: string?, error: string?, blockers: { string }, editable: boolean, has_link: boolean,
	change: { name: string, branch: string, base: string?, title: string, body: string, keep_pushing: boolean? }?,
	validations: { Validation }, commits: { { title: string, added: number, removed: number } },
	actions: { { key: string, label: string, version: string } },
}

local function stage_tone(stage_key: string): "neutral" | "good" | "warn" | "bad" | "info"
	if stage_key == "ready" or stage_key == "merged" or stage_key == "bookmarked" then
		return "good"
	elseif stage_key == "failed" or stage_key == "closed" then
		return "bad"
	elseif stage_key == "outdated" or stage_key == "follow_up" then
		return "warn"
	elseif stage_key == "writing" or stage_key == "opening" or stage_key == "merging" or stage_key == "updating" then
		return "info"
	end
	return "neutral"
end

local function stage_heading(view: Review): string
	local key = view.stage_key
	if key == "bookmarked" then
		return "Saved locally"
	elseif key == "follow_up" then
		return "Review remaining changes"
	elseif key == "merged" then
		return "Pull request merged"
	elseif key == "closed" then
		return "Pull request closed"
	elseif view.change and not view.change.base then
		return "Local bookmark"
	elseif key == "ready" or key == "merging" then
		return "Merge pull request"
	elseif key == "in_review" or key == "updating" then
		return "Pull request"
	elseif key == "draft" or key == "outdated" or key == "opening" or key == "publishing" then
		return "Open a pull request"
	end
	return "Review changes"
end

local function render_steps(view: Review, compact: boolean): heiko.Piece
	local items: { heiko.Piece } = {}
	for index, name in view.steps do
		local step_idx = index - 1
		local active = step_idx == view.step
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.badge(tostring(index), active),
					ui.style(ui.text(name), { text = if active then "body" else "caption" }),
				}),
				{ spacing = "small", align = "center" }
			)
		)
	end
	if compact then
		return kit.stack(chunk_rows(items, 2), "none")
	end
	return ui.style(ui.row(items), { spacing = "normal", align = "center" })
end

local function render_validation(item: Validation): heiko.Piece
	local freshness = item.freshness
	local freshness_label: string = if freshness.kind == "current"
		then "current"
		elseif freshness.kind == "stale" then string.format("stale, now %s", freshness.now_short)
		else "revision unknown"
	local freshness_tone: "neutral" | "good" | "warn" | "bad" | "info" = if freshness.kind == "current"
		then "good"
		elseif freshness.kind == "stale" then "warn"
		else "neutral"

	local outcome_tone: "neutral" | "good" | "warn" | "bad" | "info" = if item.outcome == "passed"
		then "good"
		elseif item.outcome == "failed" then "bad"
		elseif item.outcome == "running" then "info"
		else "neutral"

	local on_label = "on " .. item.on_short
	return ui.style(
		ui.stack({
			ui.style(
				ui.row({
					kit.caption(item.kind),
					kit.caption(item.outcome, outcome_tone),
				}),
				{ justify = "between", align = "center", spacing = "small" }
			),
			ui.style(
				ui.text(string.format("%s · %s", on_label, freshness_label)),
				{ text = "caption", tone = freshness_tone }
			),
		}),
		{ spacing = "none" }
	)
end

local function render(
	view: Review,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state = window.state
	local viewport_width = window.viewport.width
	local compact = viewport_width < 720
	local available = math.max(200, viewport_width - (if state.sidebar then 244 else 0))
	local change = view.change

	local nav_buttons: { heiko.Piece } = {}
	if view.has_link then
		table.insert(
			nav_buttons,
			ui.style(
				ui.button(
					"Open on GitHub",
					{ kind = "review_open_link", run = view.run },
					"review-open-link"
				),
				{ variant = "ghost" }
			)
		)
	end
	table.insert(
		nav_buttons,
		ui.style(ui.button("Back to run", { kind = "review_back_to_run" }, "review-back-to-run"), { variant = "ghost" })
	)

	local top_left = ui.style(
		ui.row({
			kit.caption("Review & ship"),
			kit.caption("/"),
			kit.body(view.title),
		}),
		{ spacing = "small", align = "center" }
	)
	local header: heiko.Piece = if compact
		then ui.style(
			ui.stack({
				top_left,
				render_steps(view, true),
				ui.style(ui.row(nav_buttons), { spacing = "small", align = "center" }),
			}),
			{ spacing = "small" }
		)
		-- Title, steps and links do not fit one line beside the sidebar
		-- in a narrow desktop window: the title takes its own line.
		elseif available < 900 then ui.style(
			ui.stack({
				top_left,
				ui.style(
					ui.row({
						render_steps(view, false),
						ui.style(ui.row(nav_buttons), { spacing = "small", align = "center" }),
					}),
					{ justify = "between", align = "center", spacing = "normal" }
				),
			}),
			{ spacing = "small" }
		)
		else ui.style(
			ui.row({
				top_left,
				ui.style(
					ui.row({
						render_steps(view, false),
						ui.style(ui.row(nav_buttons), { spacing = "small", align = "center" }),
					}),
					{ spacing = "normal", align = "center" }
				),
			}),
			{ justify = "between", align = "center", spacing = "normal" }
		)

	local main_items: { heiko.Piece } = {
		kit.title(stage_heading(view)),
	}

	table.insert(main_items, kit.caption(view.stage, stage_tone(view.stage_key)))
	if change then
		local branch = if change.base then change.branch .. " → " .. change.base else change.branch
		table.insert(main_items, kit.caption(change.name .. " · " .. branch, "info"))
	end
	if view.review_label then
		table.insert(main_items, kit.caption(view.review_label))
	end

	if type(view.error) == "string" and #view.error > 0 then
		table.insert(main_items, ui.style(ui.text(view.error), { tone = "bad" }))
	end

	if #view.blockers > 0 then
		local blocker_items: { heiko.Piece } = {}
		for _, blocker in view.blockers do
			table.insert(blocker_items, ui.style(ui.text(blocker), { tone = "warn" }))
		end
		table.insert(main_items, kit.stack(blocker_items, "none"))
	end

	if change then
		if view.editable then
			table.insert(main_items, children["pr-title"])
			table.insert(main_items, children["pr-body"])
		else
			table.insert(main_items, ui.style(ui.text(change.title), { text = "heading" }))
			if #change.body > 0 then
				table.insert(main_items, ui.prose(change.body))
			end
		end
		if change.keep_pushing ~= nil then
			local mode = if change.keep_pushing
				then "Later commits push automatically to this pull request."
				else "Later commits stay local until you push."
			table.insert(main_items, kit.caption(mode))
		end
	end

	local rail_items: { heiko.Piece } = {}

	if #view.commits > 0 then
		local commit_items: { heiko.Piece } = {
			kit.caption(string.format("Original commits · %d", #view.commits)),
		}
		for _, commit in view.commits do
			local stat = string.format("+%d -%d", commit.added, commit.removed)
			table.insert(
				commit_items,
				ui.style(
					ui.row({
						ui.style(ui.text(commit.title), { text = "body", grow = true }),
						kit.mono(stat),
					}),
					{ justify = "between", align = "start", spacing = "small" }
				)
			)
		end
		table.insert(rail_items, kit.stack(commit_items, "small"))
	end

	if #view.validations > 0 then
		local val_items: { heiko.Piece } = {
			kit.caption("Validation"),
		}
		for _, item in view.validations do
			table.insert(val_items, render_validation(item))
		end
		table.insert(rail_items, kit.stack(val_items, "small"))
	end

	-- On a phone the open and merge actions stay in a footer, so the
	-- primary action is in reach however long the draft is. On desktop
	-- they close the right rail.
	local action_items: { heiko.Piece } = {}

	for _, action in view.actions do
		local preference = action.key == "ship-auto-push"
		local secondary = preference or (action.key == "review-draft-write" and #view.actions > 1)
		table.insert(
			if preference then main_items else action_items,
			ui.style(
				ui.button(
					action.label,
					{ kind = "review_submit", run = view.run, version = action.version },
					action.key
				),
				{ variant = if secondary then "secondary" else "primary" }
			)
		)
	end

	if compact then
		for _, item in rail_items do
			table.insert(main_items, item)
		end
		local body: heiko.Piece = kit.stack(main_items, "normal")
		if #action_items > 0 then
			body = ui.with_footer(body, kit.stack(action_items, "small"))
		end
		return ui.with_header(header, body)
	end
	for _, item in action_items do
		table.insert(rail_items, item)
	end

	local main_col = ui.style(ui.stack(main_items), { spacing = "normal", max_width = 740 })
	if #rail_items > 0 then
		local rail = kit.stack(rail_items, "normal")
		return ui.with_header(header, ui.split(rail, main_col, 320, "right"))
	end
	return ui.with_header(header, main_col)
end

return table.freeze({ render = render })
