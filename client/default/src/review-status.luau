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
		local tone: "neutral" | "good" | "info" = if step_idx < view.step
			then "good"
			elseif step_idx == view.step then "info"
			else "neutral"
		local label = string.format("%d %s", index, name)
		table.insert(items, ui.style(ui.text(label), { text = "caption", tone = tone }))
	end
	if compact then
		return ui.style(ui.stack(chunk_rows(items, 2)), { spacing = "none" })
	end
	return ui.style(ui.row(items), { spacing = "small" })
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
	if compact then
		return ui.style(
			ui.stack({
				ui.style(
					ui.text(string.format("%s · %s · %s", item.repo, item.kind, item.outcome)),
					{ tone = outcome_tone }
				),
				ui.style(
					ui.text(string.format("%s · %s", on_label, freshness_label)),
					{ text = "caption", tone = freshness_tone }
				),
			}),
			{ spacing = "none" }
		)
	end

	return ui.style(
		ui.row({
			ui.style(ui.text(item.repo), { text = "caption" }),
			ui.style(ui.text(item.kind), { text = "caption" }),
			ui.style(ui.text(item.outcome), { tone = outcome_tone }),
			ui.style(ui.text(on_label), { text = "caption" }),
			ui.style(ui.text(freshness_label), { text = "caption", tone = freshness_tone }),
		}),
		{ spacing = "small" }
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

	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Review & ship"), { text = "caption" }),
		ui.style(ui.text(view.title), { text = "heading" }),
	}

	if selected_repo then
		table.insert(
			header_items,
			ui.style(
				ui.text(string.format("%s (%s -> %s)", selected_repo.name, selected_repo.head_branch, selected_repo.base_branch)),
				{ text = "caption", tone = "info" }
			)
		)
	end

	table.insert(header_items, render_steps(view, compact))

	local stage_parts: { heiko.Piece } = {
		ui.style(ui.text(view.stage), { text = "caption", tone = stage_tone(view.stage_key) }),
	}
	if type(view.review_label) == "string" and #view.review_label > 0 then
		table.insert(stage_parts, ui.style(ui.text(view.review_label), { text = "caption" }))
	end
	table.insert(header_items, ui.style(ui.row(stage_parts), { spacing = "small" }))

	if type(view.summary) == "string" and #view.summary > 0 then
		table.insert(header_items, ui.style(ui.text(view.summary), { text = "caption" }))
	end

	local header = ui.style(ui.stack(header_items), { spacing = "small" })

	local body_items: { heiko.Piece } = {}

	if type(view.error) == "string" and #view.error > 0 then
		table.insert(body_items, ui.style(ui.text(view.error), { tone = "bad" }))
	end

	if #view.blockers > 0 then
		local blocker_items: { heiko.Piece } = {}
		for _, blocker in view.blockers do
			table.insert(blocker_items, ui.style(ui.text(blocker), { tone = "warn" }))
		end
		table.insert(body_items, ui.style(ui.stack(blocker_items), { spacing = "none" }))
	end

	-- Navigation and safe external link controls (read-only).
	local nav_buttons: { heiko.Piece } = {}
	if selected_repo and selected_repo.link then
		table.insert(
			nav_buttons,
			ui.button(
				selected_repo.link.label,
				{ kind = "review_open_link", repo = selected_repo.repo },
				"review-open-link"
			)
		)
	end
	table.insert(
		nav_buttons,
		ui.button("Back to run", { kind = "review_back_to_run" }, "review-back-to-run")
	)
	local nav_per_row = if compact then 1 else 2
	for _, line in chunk_rows(nav_buttons, nav_per_row) do
		table.insert(body_items, line)
	end

	-- Multi-repository selector (preserves full opaque repo + revision).
	if #view.repos > 1 then
		local repo_items: { heiko.Piece } = {
			ui.style(ui.text("Repositories"), { text = "caption" }),
		}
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
					{ selected = repo.selected }
				)
			)
		end
		local per_row = if compact then 1 else math.clamp(math.floor(available / 220), 2, 4)
		for _, line in chunk_rows(repo_buttons, per_row) do
			table.insert(repo_items, line)
		end
		table.insert(body_items, ui.style(ui.stack(repo_items), { spacing = "small" }))
	end

	local footer_items: { heiko.Piece } = {}

	-- Pull request write & per-repository draft editors (#357).
	local review_draft_state = if state then state.review_draft else nil
	if review_draft_state ~= nil then
		table.insert(body_items, review_draft.render(review_draft_state, nav, children, window))
	end

	-- Pull request open control (#358).
	local review_open_state = if state then state.review_open else nil
	if review_open_state ~= nil then
		local open = review_open.render(review_open_state, window, nav)
		if open then
			table.insert(footer_items, open)
		end
	end

	-- Pull request merge control (#359).
	local review_merge_state = if state then state.review_merge else nil
	if review_merge_state ~= nil then
		local merge = review_merge.render(review_merge_state, window, nav)
		if merge then
			table.insert(footer_items, merge)
		end
	end

	-- Validation rows bound to revision freshness.
	if #view.validations > 0 then
		local val_items: { heiko.Piece } = {
			ui.style(ui.text("Validation"), { text = "caption" }),
		}
		for _, item in view.validations do
			table.insert(val_items, render_validation(item, compact))
		end
		table.insert(body_items, ui.style(ui.stack(val_items), { spacing = "small" }))
	end

	-- Commits for the selected repository.
	if #view.commits > 0 then
		local commit_items: { heiko.Piece } = {
			ui.style(ui.text(string.format("Commits (%d)", #view.commits)), { text = "caption" }),
		}
		for _, commit in view.commits do
			local stat = string.format("+%d -%d", commit.added, commit.removed)
			if compact then
				table.insert(
					commit_items,
					ui.style(
						ui.stack({
							ui.text(commit.title),
							ui.style(ui.text(stat), { text = "caption" }),
						}),
						{ spacing = "none" }
					)
				)
			else
				table.insert(
					commit_items,
					ui.style(
						ui.row({
							ui.text(commit.title),
							ui.style(ui.text(stat), { text = "caption" }),
						}),
						{ spacing = "small" }
					)
				)
			end
		end
		table.insert(body_items, ui.style(ui.stack(commit_items), { spacing = "small" }))
	end

	-- Native diff slot when applicable.
	if type(view.diff_slot) == "string" and #view.diff_slot > 0 then
		local diff = children[view.diff_slot]
		if diff then
			table.insert(body_items, diff)
		end
	end

	-- Landed VCS changes summary when present.
	local vcs_landed_view: any = (state and state.vcs_landed) or window.vcs_landed
	if vcs_landed_view ~= nil and #vcs_landed_view.landings > 0 then
		table.insert(body_items, vcs_landed.render(vcs_landed_view, window, nav, children))
	end

	local body: heiko.Piece = ui.style(ui.stack(body_items), { spacing = "normal" })
	if #footer_items > 0 then
		local footer = if #footer_items == 1
			then footer_items[1]
			else ui.style(ui.stack(footer_items), { spacing = "small" })
		body = ui.with_footer(body, footer)
	end
	return ui.with_header(header, body)
end

return table.freeze({ render = render })
