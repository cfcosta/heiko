--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_repo_draft(
	repo: any,
	children: heiko.RootChildren
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		ui.style(
			ui.text(string.format("%s (%s -> %s)", repo.name, repo.head_branch, repo.base_branch)),
			{ text = "caption", tone = "info" }
		),
	}
	if type(repo.state_label) == "string" and #repo.state_label > 0 then
		table.insert(header_parts, ui.style(ui.text(repo.state_label), { text = "caption" }))
	end

	local items: { heiko.Piece } = {
		ui.style(ui.row(header_parts), { spacing = "small" }),
	}

	if repo.editable then
		local title_input = children[repo.title_slot]
		if title_input then
			table.insert(items, title_input)
		else
			table.insert(items, ui.style(ui.text(repo.title), { text = "heading" }))
		end
		local body_input = children[repo.body_slot]
		if body_input then
			table.insert(items, body_input)
		elseif type(repo.body) == "string" and #repo.body > 0 then
			table.insert(items, ui.prose(repo.body))
		end
	else
		table.insert(items, ui.style(ui.text(repo.title), { text = "heading" }))
		if type(repo.body) == "string" and #repo.body > 0 then
			table.insert(items, ui.prose(repo.body))
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	view_arg: any,
	_nav: heiko.Navigation,
	children: heiko.RootChildren,
	window: any?
): heiko.Piece
	local view = if window and window.state and window.state.review_draft ~= nil
		then window.state.review_draft
		else view_arg
	local items: { heiko.Piece } = {}

	if view.write_state.kind == "writing" then
		table.insert(
			items,
			ui.style(ui.text("Writing pull request..."), { text = "caption", tone = "info" })
		)
	elseif view.write_state.kind == "failed" then
		if type(view.write_state.message) == "string" and #view.write_state.message > 0 then
			table.insert(items, ui.style(ui.text(view.write_state.message), { tone = "bad" }))
		end
	elseif type(view.error) == "string" and #view.error > 0 then
		table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
	end

	if view.can_write and view.write_state.kind ~= "writing" and view.write_state.kind ~= "unavailable" then
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.style(
						ui.button(
							view.write_label,
							{
								kind = "review_draft_write",
								run = view.run,
							},
							"review-draft-write"
						),
						{ variant = "secondary" }
					),
				}),
				{ align = "center" }
			)
		)
	end

	local selected_repo: string? = if window and window.state and window.state.review_status ~= nil
		then window.state.review_status.selected_repo
		else nil
	local any_editable = false
	for _, repo in view.repos do
		if repo.editable then
			any_editable = true
			break
		end
	end
	local rendered_any = false
	for _, repo in view.repos do
		if any_editable or selected_repo == nil or repo.repo == selected_repo then
			table.insert(items, render_repo_draft(repo, children))
			rendered_any = true
		end
	end
	if not rendered_any and #view.repos > 0 then
		table.insert(items, render_repo_draft(view.repos[1], children))
	end

	return ui.style(ui.stack(items), { spacing = "normal" })
end

return table.freeze({ render = render })
