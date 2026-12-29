--!strict

local heiko = require("@heiko")
local issue_triage = require("./issue-triage")
local ui = heiko.ui
local kit = require("./ui-kit")
local editor = require("./issue-editor")
local chunk_rows = kit.chunk_rows

type Dependency = { id: string, title: string }
type Detail = {
	target: issue_triage.Target,
	found: boolean,
	title: string,
	description: string,
	column: string,
	priority: string,
	tags: { string },
	runs: { { id: string, title: string, kind: "working" | "created in" } },
	waits_on: { Dependency },
	blocks: { Dependency },
	prs: { { repo: string, number: number, state: string } },
	can_launch: boolean,
	can_edit: boolean,
} & ({ launch_state: "idle" | "pending" } | { launch_state: "failed", launch_error: string })

local function render_dep(relation: string, dep: Dependency, target: issue_triage.Target, compact: boolean): heiko.Piece
	local btn = ui.style(
		ui.button(
			dep.title,
			kit.dispatch({ kind = "issue_detail_open_dep", target = target, dependency = dep.id }),
			"issue-dep-" .. dep.id
		),
		{ accessible_name = dep.title, variant = "ghost" }
	)
	if compact then
		return ui.style(
			ui.stack({
				kit.caption(relation .. " · " .. dep.id),
				btn,
			}),
			{ surface = "inset", spacing = "none" }
		)
	end
	return ui.style(
		ui.row({
			ui.style(
				ui.row({
					kit.caption(relation),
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
	detail: Detail,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local edit: editor.View? = window.state.issue_editor
	if edit then
		return editor.render(edit, children)
	end
	local compact = window.viewport.width < 720
	local available = math.max(200, window.viewport.width - (if window.state.sidebar then 244 else 0))

	local moves: issue_triage.View? = window.state.issue_triage
	local triage = if moves then issue_triage.render(moves, children) else nil
	local meta_items: { heiko.Piece } = {
		ui.style(
			ui.button("← Issues", kit.dispatch({ kind = "issue_detail_back" }), "issue-back-btn"),
			{ variant = "ghost" }
		),
		kit.caption(detail.target.id),
	}
	if kit.non_empty(detail.column) then
		table.insert(meta_items, ui.badge(detail.column, false))
	end
	local action_items: { heiko.Piece } = {}
	if detail.can_edit then
		table.insert(
			action_items,
			ui.style(
				ui.button(
					"Edit",
					kit.dispatch({ kind = "issue_detail_open_edit", target = detail.target }),
					"issue-edit"
				),
				{ variant = "secondary" }
			)
		)
	end
	if detail.launch_state == "pending" then
		table.insert(action_items, kit.caption("Starting…", "info"))
	elseif detail.can_launch then
		local launch_label = if detail.target.owner ~= "personal"
			then "Set up run"
			elseif detail.launch_state == "failed" then "Retry start"
			else "Start run"
		table.insert(
			action_items,
			ui.style(
				ui.button(
					launch_label,
					kit.dispatch({ kind = "issue_detail_start_run", target = detail.target }),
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
				ui.style(
					ui.row({ meta_row, actions_row }),
					{ spacing = "small", align = "center", justify = "between" }
				)
			)
		else
			table.insert(header_items, meta_row)
		end
	end

	if detail.launch_state == "failed" and kit.non_empty(detail.launch_error) then
		table.insert(header_items, kit.caption(detail.launch_error, "bad"))
	end

	local header = kit.stack(header_items, "small")

	if not detail.found then
		return ui.with_header(
			header,
			ui.style(
				ui.stack({
					kit.heading(detail.title),
					ui.style(ui.text("This issue is no longer available in this workspace."), { tone = "neutral" }),
				}),
				{ spacing = "normal" }
			)
		)
	end

	local body_items: { heiko.Piece } = {
		ui.row({ ui.badge(detail.target.id, false) }),
		kit.title(detail.title),
	}

	if compact and triage then
		table.insert(body_items, triage)
	end

	if not kit.non_empty(detail.description) then
		table.insert(body_items, kit.caption("No description provided."))
	else
		table.insert(body_items, kit.body(detail.description))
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
			kit.caption("Runs"),
		}
		for _, run in detail.runs do
			local open = ui.style(
				ui.button(
					run.title,
					kit.dispatch({ kind = "issue_detail_open_run", target = detail.target, run = run.id }),
					"issue-run-" .. run.id
				),
				{ accessible_name = run.title, variant = "ghost" }
			)
			if compact then
				table.insert(
					run_items,
					ui.style(
						ui.row({ open, kit.caption(run.kind) }),
						{ surface = "inset", spacing = "small", align = "center", justify = "between" }
					)
				)
			else
				table.insert(
					run_items,
					ui.style(
						ui.row({ open, kit.caption(run.kind) }),
						{ surface = "inset", spacing = "small", align = "center", justify = "between" }
					)
				)
			end
		end
		table.insert(body_items, ui.style(ui.stack(run_items), { surface = "panel", spacing = "small" }))
	end

	if #detail.waits_on > 0 or #detail.blocks > 0 then
		local dep_items: { heiko.Piece } = {
			kit.caption("Dependencies"),
		}
		for _, dep in detail.waits_on do
			table.insert(dep_items, render_dep("Blocked by", dep, detail.target, compact))
		end
		for _, dep in detail.blocks do
			table.insert(dep_items, render_dep("Blocks", dep, detail.target, compact))
		end
		table.insert(body_items, ui.style(ui.stack(dep_items), { surface = "panel", spacing = "small" }))
	end

	if #detail.prs > 0 then
		local pr_items: { heiko.Piece } = {
			kit.caption("Pull requests"),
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
						kit.caption("Column"),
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
						kit.caption("Priority"),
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
			local rail = kit.stack(rail_items, "normal")
			return ui.with_header(header, ui.split(rail, main_content, 280, "right"))
		end
	end

	return ui.with_header(header, main_content)
end

return table.freeze({ render = render })
