--!strict

local heiko = require("heiko")
local ui = heiko.ui

export type Controls = {
	choose: (string) -> heiko.Action,
	cancel: () -> heiko.Action,
	save: () -> heiko.Action,
}

local status: { [string]: string? } = {
	loading = "Loading the issue…",
	choose_draft = "Choose the draft to continue.",
	saving = "Saving…",
	conflict = "The issue changed before this draft was saved.",
	denied = "Access to edit this issue was denied.",
	rejected = "The draft could not be saved.",
	needs_review = "Check the status of the save before submitting again.",
}

local function render(view: heiko.IssueForm, controls: Controls): heiko.Piece
	local children: { heiko.Piece } = {
		ui.style(ui.text("Edit issue " .. view.issue), { text = "heading" }),
	}
	local message = status[view.phase]
	if message then
		table.insert(children, ui.text(message))
	end
	if view.phase == "choose_draft" then
		for _, draft in view.drafts do
			local name = if draft.title == "" then "Untitled draft" else draft.title
			table.insert(children, ui.button(name, controls.choose(draft.session), "issue-draft-" .. draft.session))
		end
	elseif view.phase ~= "loading" and view.phase ~= "denied" then
		table.insert(children, ui.text("Title"))
		table.insert(children, ui.input("issue-edit-title", "Title", "title"))
		table.insert(children, ui.text("Description"))
		table.insert(children, ui.input("issue-edit-description", "Description", "description"))
	end
	if view.phase == "conflict" and view.latest_title then
		table.insert(children, ui.style(ui.text("Current issue"), { text = "heading" }))
		table.insert(children, ui.text(view.latest_title))
		if view.latest_description and view.latest_description ~= "" then
			table.insert(children, ui.text(view.latest_description))
		end
	end
	local actions: { heiko.Piece } = {}
	if view.phase ~= "saving" then
		table.insert(actions, ui.button("Cancel", controls.cancel(), "issue-edit-cancel"))
	end
	if view.can_save then
		local label = "Save"
		if view.phase == "rejected" then
			label = "Retry save"
		elseif view.phase == "conflict" then
			label = "Save against current issue"
		end
		table.insert(actions, ui.button(label, controls.save(), "issue-edit-save"))
	end
	if #actions > 0 then
		table.insert(children, ui.row(actions))
	end
	return ui.stack(children)
end

return table.freeze({ render = render })
