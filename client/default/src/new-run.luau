--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render_launch_row(
	launch: any,
	compact: boolean
): heiko.Piece
	local is_failed = launch.status.kind == "failed"
	local state_word = if is_failed then "Not started" else "Starting…"
	local state_tone: "bad" | "neutral" = if is_failed then "bad" else "neutral"

	local head: heiko.Piece
	if compact then
		local meta_parts: { heiko.Piece } = { kit.caption(state_word, state_tone) }
		if type(launch.model) == "string" and #launch.model > 0 then
			table.insert(meta_parts, kit.caption(launch.model))
		end
		head = kit.stack({
			ui.text(launch.headline),
			kit.row(meta_parts, "small", "center"),
		}, "none")
	else
		local head_parts: { heiko.Piece } = {
			ui.text(launch.headline),
			kit.caption(state_word, state_tone),
		}
		if type(launch.model) == "string" and #launch.model > 0 then
			table.insert(head_parts, kit.caption(launch.model))
		end
		head = kit.row(head_parts, "small", "center")
	end

	local items: { heiko.Piece } = { head }

	if launch.status.kind == "failed" then
		if type(launch.status.reason) == "string" and #launch.status.reason > 0 then
			table.insert(items, kit.caption(launch.status.reason, "bad"))
		end
		local actions: { heiko.Piece } = {
			kit.button(
				"Retry",
				{
					kind = "new_run_retry_launch",
					request = launch.request,
				},
				"launch-retry-" .. launch.request,
				"secondary"
			),
			kit.button(
				"Edit",
				{
					kind = "new_run_edit_launch",
					request = launch.request,
				},
				"launch-edit-" .. launch.request,
				"secondary"
			),
			kit.button(
				"Dismiss",
				{
					kind = "new_run_dismiss_launch",
					request = launch.request,
				},
				"launch-dismiss-" .. launch.request,
				"ghost"
			),
		}
		table.insert(items, kit.row(actions, "small", "center"))
	end

	return kit.stack(items, "small")
end

local function render_recent_row(
	recent: any,
	compact: boolean
): heiko.Piece
	local open_btn = ui.style(
		ui.button(
			recent.title,
			{
				kind = "new_run_open_recent_run",
				run = recent.run,
			},
			"recent-run-" .. recent.run
		),
		{ accessible_name = recent.title, variant = "ghost", grow = not compact }
	)
	local meta = kit.mono(recent.status)
	if compact then
		return kit.stack({ open_btn, meta }, "none")
	end
	return ui.style(ui.row({ open_btn, meta }), { justify = "between", align = "center", spacing = "normal" })
end

local function render_ready_issue_row(
	owner: string,
	issue: any
): heiko.Piece
	local id_text = kit.mono(issue.id)
	local open_btn = ui.style(
		ui.button(
			issue.title,
			{
				kind = "issues_board_open_issue",
				target = { owner = owner, id = issue.id },
			},
			"ready-issue-" .. issue.id
		),
		{ accessible_name = issue.title, variant = "ghost", grow = true }
	)
	local left = ui.style(ui.row({ id_text, open_btn }), { spacing = "normal", align = "center", grow = true })
	if type(issue.priority) == "string" and #issue.priority > 0 then
		local pri = ui.badge(issue.priority, false)
		return kit.action_row({ left, ui.style(ui.row({ pri }), { spacing = "small", align = "center" }) })
	end
	return kit.action_row({ left })
end

local function render(
	view: any,
	window: any,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local owner_name = window.state.owner.name
	local compact = window.viewport.width < 720
	local phone_nav = window.state.phone_navigation ~= nil

	local body_items: { heiko.Piece } = {}
	if children.composer then
		table.insert(body_items, kit.display_title(view.headline, compact))
		table.insert(body_items, children.composer)
	else
		table.insert(body_items, kit.caption("Waiting for the workspace…"))
	end

	if #view.launches > 0 then
		local launch_items: { heiko.Piece } = {}
		for index, launch in view.launches do
			if index > 1 then
				table.insert(launch_items, ui.rule())
			end
			table.insert(launch_items, render_launch_row(launch, compact))
		end
		table.insert(
			body_items,
			ui.style(ui.stack(launch_items), { surface = "card", spacing = "small" })
		)
	end

	local ready_issues = view.ready_issues
	if #ready_issues > 0 then
		local issue_rows: { heiko.Piece } = {}
		for index, issue in ready_issues do
			if index > 1 then
				table.insert(issue_rows, ui.rule())
			end
			table.insert(issue_rows, render_ready_issue_row(window.state.owner.id, issue))
		end
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					kit.caption("Ready to pick up"),
					ui.style(ui.stack(issue_rows), { surface = "card", spacing = "small" }),
				}),
				{ spacing = "small" }
			)
		)
	elseif #view.recent_runs > 0 then
		local recent_rows: { heiko.Piece } = {}
		for index, recent in view.recent_runs do
			if index > 1 then
				table.insert(recent_rows, ui.rule())
			end
			table.insert(recent_rows, render_recent_row(recent, compact))
		end
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					kit.caption("Recent runs"),
					ui.style(ui.stack(recent_rows), { surface = "card", spacing = "small" }),
				}),
				{ spacing = "small" }
			)
		)
	end

	local main_column = ui.style(ui.stack(body_items), { max_width = 680, spacing = "large" })
	local body = kit.stack({ main_column }, "none")
	if phone_nav then
		return body
	end
	local top_parts: { heiko.Piece } = {}
	if owner_name ~= "" then
		table.insert(top_parts, kit.caption(owner_name))
		table.insert(top_parts, kit.caption("/"))
	end
	table.insert(top_parts, kit.body("New run"))
	local header = ui.style(ui.row(top_parts), { align = "center", spacing = "small" })
	return ui.with_header(header, body)
end

return table.freeze({ render = render })
