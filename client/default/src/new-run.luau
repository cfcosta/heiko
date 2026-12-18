--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function render_launch_row(
	launch: any,
	revision: string,
	compact: boolean
): heiko.Piece
	local is_failed = launch.status.kind == "failed"
	local state_word = if is_failed then "Not started" else "Starting…"
	local state_tone: "bad" | "neutral" = if is_failed then "bad" else "neutral"

	local head_parts: { heiko.Piece } = {
		ui.text(launch.headline),
		kit.caption(state_word, state_tone),
	}
	if type(launch.model) == "string" and #launch.model > 0 then
		table.insert(head_parts, kit.caption(launch.model))
	end
	local head = if compact
		then kit.stack(head_parts, "none")
		else kit.row(head_parts, "small")

	local items: { heiko.Piece } = { head }

	if launch.status.kind == "failed" then
		if type(launch.status.reason) == "string" and #launch.status.reason > 0 then
			table.insert(items, kit.caption(launch.status.reason, "bad"))
		end
		local actions: { heiko.Piece } = {
			ui.button(
				"Retry",
				{
					kind = "new_run_retry_launch",
					request = launch.request,
					revision = revision,
				},
				"launch-retry-" .. launch.request
			),
			ui.button(
				"Edit",
				{
					kind = "new_run_edit_launch",
					request = launch.request,
					revision = revision,
				},
				"launch-edit-" .. launch.request
			),
			ui.button(
				"Dismiss",
				{
					kind = "new_run_dismiss_launch",
					request = launch.request,
					revision = revision,
				},
				"launch-dismiss-" .. launch.request
			),
		}
		if compact then
			table.insert(items, kit.stack(actions, "small"))
		else
			table.insert(items, kit.row(actions, "small"))
		end
	end

	return kit.stack(items, "small")
end

local function active_project_name(view: any, window: any): string
	local target: any = if type(view.project) == "string" and #view.project > 0
		then view.project
		elseif window ~= nil and window.navigation ~= nil then window.navigation.project
		else nil
	if type(target) == "string" and #target > 0 then
		local projects = if window ~= nil and window.navigation ~= nil then window.navigation.projects else nil
		if type(projects) == "table" then
			for _, project in projects do
				if project.id == target and type(project.name) == "string" and #project.name > 0 then
					return project.name
				end
			end
		end
		return target
	end
	return ""
end

local function render_recent_row(
	recent: any,
	revision: string,
	compact: boolean
): heiko.Piece
	local open_btn = ui.style(
		ui.button(
			recent.title,
			{
				kind = "new_run_open_recent_run",
				run = recent.run,
				revision = revision,
			},
			"recent-run-" .. recent.run
		),
		{ accessible_name = recent.title, variant = "ghost", grow = not compact }
	)
	local meta = kit.mono(kit.run_group(recent.status))
	if compact then
		return kit.stack({ open_btn, meta }, "none")
	end
	return ui.style(ui.row({ open_btn, meta }), { justify = "between", align = "center", spacing = "normal" })
end

local function render_ready_issue_row(
	issue: any
): heiko.Piece
	local id_text = kit.mono(issue.id)
	local open_btn = ui.style(
		ui.button(
			issue.title,
			{
				kind = "issues_board_open_issue",
				issue = issue.id,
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
	view_arg: any,
	window: any,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local view = if window and window.state and window.state.new_run ~= nil
		then window.state.new_run
		else view_arg
	local compact = window.viewport.width < 720
	local project_name = active_project_name(view, window)

	local top_parts: { heiko.Piece } = {}
	if project_name ~= "" then
		table.insert(top_parts, kit.caption(project_name))
		table.insert(top_parts, kit.caption("/"))
	end
	table.insert(top_parts, kit.body("New run"))
	local header = ui.style(ui.row(top_parts), { align = "center", spacing = "small" })

	local body_items: { heiko.Piece } = {
		kit.display_title(view.headline, compact),
	}

	if view.has_composer_slot then
		local composer = children["composer"] or children["native/new-run-composer"]
		if composer ~= nil then
			table.insert(body_items, composer)
		end
	end

	if #view.launches > 0 then
		local launch_items: { heiko.Piece } = {}
		for _, launch in view.launches do
			table.insert(launch_items, render_launch_row(launch, view.revision, compact))
		end
		table.insert(body_items, kit.stack(launch_items, "small"))
	end

	local ready_issues = if type(view.ready_issues) == "table" then view.ready_issues else {}
	if #ready_issues > 0 then
		local issue_rows: { heiko.Piece } = {}
		for index, issue in ready_issues do
			if index > 1 then
				table.insert(issue_rows, ui.rule())
			end
			table.insert(issue_rows, render_ready_issue_row(issue))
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
			table.insert(recent_rows, render_recent_row(recent, view.revision, compact))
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
	return ui.with_header(header, kit.stack({ main_column }, "none"))
end

return table.freeze({ render = render })
