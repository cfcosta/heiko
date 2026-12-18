--!strict

local heiko = require("heiko")
local issue_triage = require("issue-triage")
local ui = heiko.ui
local kit = require("ui-kit")
local chunk_rows = kit.chunk_rows

local function render_dep(relation: string, dep: any, project: string, compact: boolean): heiko.Piece
	local btn = ui.style(
		ui.button(
			dep.title,
			kit.dispatch({ kind = "issue_detail_open_dep", project = project, issue = dep.id }),
			"issue-dep-" .. dep.id
		),
		{ accessible_name = dep.title, variant = "ghost" }
	)
	if compact then
		return ui.style(
			ui.stack({
				ui.style(ui.text(relation .. " · " .. dep.id), { text = "caption" }),
				btn,
			}),
			{ surface = "inset", spacing = "none" }
		)
	end
	return ui.style(
		ui.row({
			ui.style(
				ui.row({
					ui.style(ui.text(relation), { text = "caption" }),
					btn,
				}),
				{ spacing = "small", align = "center" }
			),
			ui.badge(dep.id, false),
		}),
		{ surface = "inset", spacing = "small", align = "center", justify = "between" }
	)
end

local function render(
	legacy_detail: any,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state: any = (window :: any).state
	local detail: any = if state ~= nil and state.issue_detail ~= nil then state.issue_detail else legacy_detail
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if (((window :: any).state and (window :: any).state.sidebar) or window.sidebar) then 244 else 0))

	local triage: heiko.Piece? = nil
	local uses_native_triage = false
	local triage_state: any = if state ~= nil and state.issue_triage ~= nil
		then state.issue_triage
		else window.issue_triage
	if triage_state ~= nil then
		triage = issue_triage.render(triage_state, window, nav, children)
	elseif detail.has_triage or detail.has_moves then
		triage = children["native/issue-detail-triage"]
		uses_native_triage = triage ~= nil
	end

	local meta_items: { heiko.Piece } = {
		ui.style(
			ui.button("← Issues", kit.dispatch({ kind = "issue_detail_back" }), "issue-back-btn"),
			{ variant = "ghost" }
		),
		ui.style(ui.text(detail.issue), { text = "caption" }),
	}
	if kit.non_empty(detail.column) then
		table.insert(meta_items, ui.badge(detail.column, false))
	end
	if detail.show_priority_pill and kit.non_empty(detail.priority) then
		table.insert(meta_items, ui.badge(detail.priority, false))
	end

	local action_items: { heiko.Piece } = {}
	if detail.can_edit and not detail.editing and not uses_native_triage then
		table.insert(
			action_items,
			ui.style(
				ui.button(
					"Edit",
					kit.dispatch({ kind = "issue_detail_open_edit", project = detail.project, issue = detail.issue }),
					"issue-edit"
				),
				{ variant = "secondary" }
			)
		)
	end
	if detail.launch_state == "pending" then
		table.insert(action_items, ui.style(ui.text("Starting…"), { text = "caption", tone = "info" }))
	elseif detail.can_launch then
		local launch_label = if detail.launch_state == "failed" then "Retry start" else "Start run"
		table.insert(
			action_items,
			ui.style(
				ui.button(
					launch_label,
					kit.dispatch({ kind = "issue_detail_start_run", project = detail.project, issue = detail.issue }),
					"issue-start-run"
				),
				{ variant = "primary" }
			)
		)
	end

	local header_items: { heiko.Piece } = {}
	if compact then
		table.insert(header_items, ui.style(ui.row(meta_items), { spacing = "small", align = "center" }))
		if #action_items > 0 then
			table.insert(header_items, ui.style(ui.row(action_items), { spacing = "small", align = "center" }))
		end
	else
		local meta_row = ui.style(ui.row(meta_items), { spacing = "small", align = "center" })
		if #action_items > 0 then
			local actions_row = ui.style(ui.row(action_items), { spacing = "small", align = "center" })
			table.insert(
				header_items,
				ui.style(ui.row({ meta_row, actions_row }), { spacing = "small", align = "center", justify = "between" })
			)
		else
			table.insert(header_items, meta_row)
		end
	end

	if kit.non_empty(detail.launch_error) then
		table.insert(header_items, ui.style(ui.text(detail.launch_error), { text = "caption", tone = "bad" }))
	end

	local header = ui.style(ui.stack(header_items), { spacing = "small" })

	if not detail.found then
		return ui.with_header(
			header,
			ui.style(
				ui.stack({
					ui.style(ui.text(detail.title), { text = "heading" }),
					ui.style(ui.text("This issue is no longer available in this project."), { tone = "neutral" }),
				}),
				{ spacing = "normal" }
			)
		)
	end

	local body_items: { heiko.Piece } = {
		ui.row({ ui.badge(detail.issue, false) }),
		ui.style(ui.text(detail.title), { text = "title" }),
	}

	if compact and triage then
		table.insert(body_items, triage)
	end

	if detail.editing then
		local edit_slot = children["native/issue-edit-form"]
		if edit_slot ~= nil then
			table.insert(body_items, edit_slot)
		else
			local edit_title = if kit.non_empty(detail.edit_title) then detail.edit_title else detail.title
			local edit_desc = if kit.non_empty(detail.edit_description) then detail.edit_description else detail.description
			local form_items: { heiko.Piece } = {
				ui.style(ui.text("Edit issue"), { text = "heading" }),
				ui.style(
					ui.stack({
						ui.style(ui.text("Title"), { text = "caption" }),
						ui.style(ui.text(edit_title), { text = "body" }),
					}),
					{ surface = "inset", spacing = "none" }
				),
				ui.style(
					ui.stack({
						ui.style(ui.text("Description"), { text = "caption" }),
						ui.style(
							ui.text(if kit.non_empty(edit_desc) then edit_desc else "No description provided."),
							{ text = if kit.non_empty(edit_desc) then "body" else "caption" }
						),
					}),
					{ surface = "inset", spacing = "none" }
				),
				ui.style(
					ui.row({
						ui.style(
							ui.button(
								"Save",
								kit.dispatch({ kind = "issue_detail_save_edit", project = detail.project, issue = detail.issue }),
								"issue-edit-save"
							),
							{ variant = "primary" }
						),
						ui.style(
							ui.button(
								"Cancel",
								kit.dispatch({ kind = "issue_detail_cancel_edit", project = detail.project, issue = detail.issue }),
								"issue-edit-cancel"
							),
							{ variant = "secondary" }
						),
					}),
					{ spacing = "small", align = "center" }
				),
			}
			table.insert(
				body_items,
				ui.style(ui.stack(form_items), {
					surface = "card",
					spacing = "small",
				})
			)
		end
	elseif not kit.non_empty(detail.description) then
		table.insert(body_items, ui.style(ui.text("No description provided."), { text = "caption" }))
	else
		table.insert(body_items, ui.style(ui.text(detail.description), { text = "body" }))
	end

	if #detail.tags > 0 then
		local tag_pieces: { heiko.Piece } = {}
		for _, tag in detail.tags do
			table.insert(tag_pieces, ui.badge(tag, false))
		end
		local tags_per_row = math.clamp(math.floor(available / 90), 2, 8)
		for _, line in chunk_rows(tag_pieces, tags_per_row) do
			table.insert(body_items, line)
		end
	end

	if #detail.runs > 0 then
		local run_items: { heiko.Piece } = {
			ui.style(ui.text("Runs"), { text = "caption" }),
		}
		for _, run in detail.runs do
			local open = ui.style(
				ui.button(run.title, kit.dispatch({ kind = "issue_detail_open_run", run = run.id }), "issue-run-" .. run.id),
				{ accessible_name = run.title, variant = "ghost" }
			)
			if compact then
				table.insert(
					run_items,
					ui.style(
						ui.row({ open, ui.style(ui.text(run.kind), { text = "caption" }) }),
						{ surface = "inset", spacing = "small", align = "center", justify = "between" }
					)
				)
			else
				table.insert(
					run_items,
					ui.style(
						ui.row({ open, ui.style(ui.text(run.kind), { text = "caption" }) }),
						{ surface = "inset", spacing = "small", align = "center", justify = "between" }
					)
				)
			end
		end
		table.insert(body_items, ui.style(ui.stack(run_items), { surface = "panel", spacing = "small" }))
	end

	if #detail.waits_on > 0 or #detail.blocks > 0 then
		local dep_items: { heiko.Piece } = {
			ui.style(ui.text("Dependencies"), { text = "caption" }),
		}
		for _, dep in detail.waits_on do
			table.insert(dep_items, render_dep("Blocked by", dep, detail.project, compact))
		end
		for _, dep in detail.blocks do
			table.insert(dep_items, render_dep("Blocks", dep, detail.project, compact))
		end
		table.insert(body_items, ui.style(ui.stack(dep_items), { surface = "panel", spacing = "small" }))
	end

	if #detail.prs > 0 then
		local pr_items: { heiko.Piece } = {
			ui.style(ui.text("Pull requests"), { text = "caption" }),
		}
		for _, pr in detail.prs do
			local label = string.format("%s #%d", pr.repo, pr.number)
			if kit.non_empty(pr.state) then
				table.insert(
					pr_items,
					ui.style(
						ui.row({ ui.text(label), ui.badge(pr.state, false) }),
						{ surface = "inset", spacing = "small", align = "center", justify = "between" }
					)
				)
			else
				table.insert(pr_items, ui.style(ui.row({ ui.text(label) }), { surface = "inset", spacing = "small" }))
			end
		end
		table.insert(body_items, ui.style(ui.stack(pr_items), { surface = "panel", spacing = "small" }))
	end

	local main_content = ui.style(ui.stack(body_items), { spacing = "normal", max_width = 760 })
	if not compact then
		local rail_items: { heiko.Piece } = {}
		if kit.non_empty(detail.column) then
			table.insert(
				rail_items,
				ui.style(
					ui.row({
						ui.style(ui.text("Column"), { text = "caption" }),
						ui.badge(detail.column, false),
					}),
					{ justify = "between", align = "center", spacing = "small" }
				)
			)
		end
		if kit.non_empty(detail.priority) then
			table.insert(
				rail_items,
				ui.style(
					ui.row({
						ui.style(ui.text("Priority"), { text = "caption" }),
						ui.badge(detail.priority, false),
					}),
					{ justify = "between", align = "center", spacing = "small" }
				)
			)
		end
		if triage then
			table.insert(rail_items, triage)
		end
		if #rail_items > 0 then
			local rail = ui.style(ui.stack(rail_items), { spacing = "normal" })
			return ui.with_header(header, ui.split(rail, main_content, 280, "right"))
		end
	end

	return ui.with_header(header, main_content)
end

return table.freeze({ render = render })
