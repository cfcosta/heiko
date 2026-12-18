--!strict

local heiko = require("heiko")
local review_draft = require("review-draft")
local review_merge = require("review-merge")
local review_open = require("review-open")
local vcs_landed = require("vcs-landed")
local ui = heiko.ui
local kit = require("ui-kit")
local chunk_rows = kit.chunk_rows

local function stage_tone(stage_key: string): "neutral" | "good" | "warn" | "bad" | "info"
	if stage_key == "ready" or stage_key == "merged" then
		return "good"
	elseif stage_key == "failed" or stage_key == "closed" then
		return "bad"
	elseif stage_key == "outdated" then
		return "warn"
	elseif stage_key == "writing" or stage_key == "opening" or stage_key == "merging" then
		return "info"
	end
	return "neutral"
end

local function stage_heading(stage_key: string, title: string?): string
	if stage_key == "working" or stage_key == "review" then
		return "Review changes"
	elseif stage_key == "writing" or stage_key == "draft" or stage_key == "outdated" or stage_key == "opening" then
		return "Open a pull request"
	elseif stage_key == "ready" or stage_key == "merging" then
		return "Merge pull request"
	elseif stage_key == "merged" then
		return "Pull request merged"
	elseif stage_key == "closed" then
		return "Pull request closed"
	elseif type(title) == "string" and #title > 0 then
		return title
	end
	return "Pull request"
end

local function find_selected_repo(view: any): any
	for _, repo in view.repos do
		if repo.selected then
			return repo
		end
	end
	return view.repos[1]
end

local function render_steps(view: any, compact: boolean): heiko.Piece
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
		return ui.style(ui.stack(chunk_rows(items, 2)), { spacing = "none" })
	end
	return ui.style(ui.row(items), { spacing = "normal", align = "center" })
end

local function render_validation(item: any, compact: boolean): heiko.Piece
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
					ui.style(ui.text(item.repo .. " · " .. item.kind), { text = "caption" }),
					ui.style(ui.text(item.outcome), { text = "caption", tone = outcome_tone }),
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
	view_arg: any,
	window: any,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state = window.state
	local view = if state and state.review_status ~= nil then state.review_status else view_arg
	local viewport_width = if state and state.viewport then state.viewport.width else window.viewport.width
	local compact = viewport_width < 720
	local available = math.max(200, viewport_width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0))
	local selected_repo = find_selected_repo(view)

	local nav_buttons: { heiko.Piece } = {}
	if selected_repo and selected_repo.link then
		table.insert(
			nav_buttons,
			ui.style(
				ui.button(
					selected_repo.link.label,
					{ kind = "review_open_link", repo = selected_repo.repo },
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
			ui.style(ui.text("Review & ship"), { text = "caption" }),
			ui.style(ui.text("/"), { text = "caption" }),
			ui.style(ui.text(view.title), { text = "body" }),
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
		ui.style(ui.text(stage_heading(view.stage_key, view.title)), { text = "title" }),
	}

	-- The stage shows with or without a repository: before anything is
	-- written there are no branch pills, only "Ready for review".
	local stage_items: { heiko.Piece } = {}
	if selected_repo then
		table.insert(stage_items, ui.badge(selected_repo.head_branch, false))
		table.insert(stage_items, ui.style(ui.text("into"), { text = "caption" }))
		table.insert(stage_items, ui.badge(selected_repo.base_branch, false))
	end
	table.insert(
		stage_items,
		ui.style(ui.text(view.stage), { text = "caption", tone = stage_tone(view.stage_key) })
	)
	table.insert(main_items, ui.style(ui.row(stage_items), { spacing = "small", align = "center" }))

	if type(view.error) == "string" and #view.error > 0 then
		table.insert(main_items, ui.style(ui.text(view.error), { tone = "bad" }))
	end

	if #view.blockers > 0 then
		local blocker_items: { heiko.Piece } = {}
		for _, blocker in view.blockers do
			table.insert(blocker_items, ui.style(ui.text(blocker), { tone = "warn" }))
		end
		table.insert(main_items, ui.style(ui.stack(blocker_items), { spacing = "none" }))
	end

	if #view.repos > 1 then
		local repo_buttons: { heiko.Piece } = {}
		for _, repo in view.repos do
			local label = string.format("%s · %s", repo.name, repo.state_label)
			table.insert(
				repo_buttons,
				ui.style(
					ui.button(
						label,
						{
							kind = "review_select_repo",
							repo = repo.repo,
							revision = repo.revision,
						},
						"review-repo-" .. repo.repo
					),
					{ selected = repo.selected, variant = "tab" }
				)
			)
		end
		local per_row = if compact then 1 else math.clamp(math.floor(available / 220), 2, 4)
		for _, line in chunk_rows(repo_buttons, per_row) do
			table.insert(main_items, line)
		end
	end

	local review_draft_state = if state then state.review_draft else nil
	if review_draft_state ~= nil then
		table.insert(main_items, review_draft.render(review_draft_state, nav, children, window))
	end

	if type(view.diff_slot) == "string" and #view.diff_slot > 0 then
		local diff = children[view.diff_slot]
		if diff then
			table.insert(main_items, diff)
		end
	end

	local vcs_landed_view: any = (state and state.vcs_landed) or window.vcs_landed
	if vcs_landed_view ~= nil and #vcs_landed_view.landings > 0 then
		table.insert(main_items, vcs_landed.render(vcs_landed_view, window, nav, children))
	end

	local rail_items: { heiko.Piece } = {}

	if #view.commits > 0 then
		local commit_items: { heiko.Piece } = {
			ui.style(ui.text(string.format("Commits · %d", #view.commits)), { text = "caption" }),
		}
		for _, commit in view.commits do
			local stat = string.format("+%d -%d", commit.added, commit.removed)
			table.insert(
				commit_items,
				ui.style(
					ui.row({
						ui.style(ui.text(commit.title), { text = "body", grow = true }),
						ui.style(ui.text(stat), { text = "mono" }),
					}),
					{ justify = "between", align = "start", spacing = "small" }
				)
			)
		end
		table.insert(rail_items, ui.style(ui.stack(commit_items), { spacing = "small" }))
	end

	if #view.validations > 0 then
		local val_items: { heiko.Piece } = {
			ui.style(ui.text("Validation"), { text = "caption" }),
		}
		for _, item in view.validations do
			table.insert(val_items, render_validation(item, compact))
		end
		table.insert(rail_items, ui.style(ui.stack(val_items), { spacing = "small" }))
	end

	-- On a phone the open and merge actions stay in a footer, so the
	-- primary action is in reach however long the draft is. On desktop
	-- they close the right rail.
	local action_items: { heiko.Piece } = {}

	local review_open_state = if state then state.review_open else nil
	if review_open_state ~= nil then
		local open = review_open.render(review_open_state, window, nav)
		if open then
			table.insert(action_items, open)
		end
	end

	local review_merge_state = if state then state.review_merge else nil
	if review_merge_state ~= nil then
		local merge = review_merge.render(review_merge_state, window, nav)
		if merge then
			table.insert(action_items, merge)
		end
	end

	if compact then
		for _, item in rail_items do
			table.insert(main_items, item)
		end
		local body: heiko.Piece = ui.style(ui.stack(main_items), { spacing = "normal" })
		if #action_items > 0 then
			body = ui.with_footer(body, ui.style(ui.stack(action_items), { spacing = "small" }))
		end
		return ui.with_header(header, body)
	end
	for _, item in action_items do
		table.insert(rail_items, item)
	end

	local main_col = ui.style(ui.stack(main_items), { spacing = "normal", max_width = 740 })
	if #rail_items > 0 then
		local rail = ui.style(ui.stack(rail_items), { spacing = "normal" })
		return ui.with_header(header, ui.split(rail, main_col, 320, "right"))
	end
	return ui.with_header(header, main_col)
end

return table.freeze({ render = render })
