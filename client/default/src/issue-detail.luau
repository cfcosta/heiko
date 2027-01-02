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
	-- The agent that asked for it, when another one did.
	asked: { by: string, answer: { kind: "reply" | "proposal", summary: string }? }?,
	runs: { { id: string, title: string, kind: "working" | "created in" } },
	waits_on: { Dependency },
	blocks: { Dependency },
	prs: { { repo: string, number: number, state: string } },
	can_ask: boolean,
	can_edit: boolean,
}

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
		kit.button("← Issues", kit.dispatch({ kind = "issue_detail_back" }), "issue-back-btn", "ghost"),
		kit.caption(detail.target.id),
	}
	if kit.non_empty(detail.column) then
		table.insert(meta_items, ui.badge(detail.column, false))
	end
	local action_items: { heiko.Piece } = {}
	if detail.can_edit then
		table.insert(
			action_items,
			kit.button(
				"Edit",
				kit.dispatch({ kind = "issue_detail_open_edit", target = detail.target }),
				"issue-edit",
				"secondary"
			)
		)
	end
	if detail.can_ask then
		table.insert(
			action_items,
			kit.button(
				"Ask agent",
				kit.dispatch({ kind = "issue_detail_ask_agent", target = detail.target }),
				"issue-ask-agent",
				"primary"
			)
		)
	end

	local header_items: { heiko.Piece } = {}
	if compact then
		table.insert(header_items, kit.action_row(meta_items))
		if #action_items > 0 then
			table.insert(header_items, kit.action_row(action_items))
		end
	else
		local meta_row = kit.action_row(meta_items)
		if #action_items > 0 then
			table.insert(
				header_items,
				kit.between({ meta_row, kit.action_row(action_items) }, "small", "center")
			)
		else
			table.insert(header_items, meta_row)
		end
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
		kit.title(detail.title),
	}

	if compact and triage then
		table.insert(body_items, triage)
	end

	if not kit.non_empty(detail.description) then
		table.insert(body_items, kit.empty_state("No description provided."))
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

	local asked = detail.asked
	if asked then
		local answer = asked.answer
		local head = kit.row({
			kit.caption("Asked by"),
			ui.style(ui.text(asked.by), { mark = "face:" .. asked.by }),
		}, "small", "center")
		local state = if not answer
			then kit.caption("Waiting for an answer")
			elseif answer.kind == "proposal" then kit.caption("Change proposed", "good")
			else kit.caption("Answered", "good")
		local asked_items: { heiko.Piece } = { kit.between({ head, state }, "small", "center") }
		if answer then
			table.insert(asked_items, ui.prose(answer.summary))
		end
		table.insert(body_items, kit.card(asked_items, "small"))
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
			table.insert(
				run_items,
				ui.style(
					ui.row({ open, kit.caption(run.kind) }),
					{ surface = "inset", spacing = "small", align = "center", justify = "between" }
				)
			)
		end
		table.insert(body_items, kit.stack(run_items, "small"))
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
		table.insert(body_items, kit.stack(dep_items, "small"))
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
		table.insert(body_items, kit.stack(pr_items, "small"))
	end

	local main_content = ui.style(ui.stack(body_items), { spacing = "normal", max_width = 760 })
	if not compact then
		local rail_items: { heiko.Piece } = {}
		if kit.non_empty(detail.column) then
			table.insert(
				rail_items,
				kit.between({ kit.caption("Column"), ui.badge(detail.column, false) }, "small", "center")
			)
		end
		-- Where it can be changed, the choices below say it.
		if kit.non_empty(detail.priority) and not triage then
			table.insert(
				rail_items,
				kit.between({ kit.caption("Priority"), ui.badge(detail.priority, false) }, "small", "center")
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
