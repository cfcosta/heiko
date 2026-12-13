--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_repo_draft(
	repo: heiko.ReviewDraftRepo,
	children: heiko.RootChildren
): heiko.Piece
	local header_parts: { heiko.Piece } = {
		ui.style(
			ui.text(string.format("%s (%s -> %s)", repo.name, repo.head_branch, repo.base_branch)),
			{ text = "caption", tone = "info" }
		),
	}
	if repo.state_label and repo.state_label ~= "" then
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
			table.insert(items, ui.text(repo.title))
		end
		local body_input = children[repo.body_slot]
		if body_input then
			table.insert(items, body_input)
		elseif repo.body ~= "" then
			table.insert(items, ui.text(repo.body))
		end
	else
		table.insert(items, ui.text(repo.title))
		if repo.body ~= "" then
			table.insert(items, ui.text(repo.body))
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	view: heiko.ReviewDraft,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {}

	if view.write_state.kind == "writing" then
		table.insert(
			items,
			ui.style(ui.text("Writing pull request..."), { text = "caption", tone = "info" })
		)
	elseif view.write_state.kind == "failed" then
		if view.write_state.message ~= "" then
			table.insert(items, ui.style(ui.text(view.write_state.message), { tone = "bad" }))
		end
	elseif view.error and view.error ~= "" then
		table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
	end

	if view.can_write and view.write_state.kind ~= "writing" and view.write_state.kind ~= "unavailable" then
		table.insert(
			items,
			ui.button(
				view.write_label,
				nav.review_draft({
					kind = "write",
					run = view.run,
					revision = view.revision,
					draft_revision = view.draft_revision,
				}),
				"review-draft-write"
			)
		)
	end

	for _, repo in view.repos do
		table.insert(items, render_repo_draft(repo, children))
	end

	return ui.style(ui.stack(items), { spacing = "normal" })
end

return table.freeze({ render = render })
