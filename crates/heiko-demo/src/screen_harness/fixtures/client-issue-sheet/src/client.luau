--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function sheet(form: heiko.IssueForm, navigation: heiko.Navigation): heiko.Piece
	local rows: { heiko.Piece } = { ui.text("Issue " .. form.issue) }
	if form.phase == "choose_draft" then
		for _, draft in form.drafts do
			table.insert(rows, ui.button(draft.title, navigation.issue_form({
				kind = "choose_draft", session = draft.session,
			}), "sheet-choice-" .. draft.session))
		end
	elseif form.phase ~= "loading" and form.phase ~= "denied" then
		table.insert(rows, ui.input("sheet-title", "Title", "title"))
		table.insert(rows, ui.input("sheet-description", "Description", "description"))
	end
	if form.phase == "loading" then table.insert(rows, ui.text("Reading issue")) end
	if form.phase == "saving" then table.insert(rows, ui.text("Saving issue")) end
	if form.phase == "conflict" then table.insert(rows, ui.text("Issue has a newer revision")) end
	if form.phase == "denied" then table.insert(rows, ui.text("Issue edit access denied")) end
	if form.phase == "rejected" then table.insert(rows, ui.text("Save rejected")) end
	if form.phase == "needs_review" then table.insert(rows, ui.text("Save needs review")) end
	if form.can_save then
		table.insert(rows, ui.button("Save from sheet", navigation.issue_form({kind = "save"}), "sheet-save"))
	end
	if form.phase ~= "saving" then
		table.insert(rows, ui.button("Close editor", navigation.issue_form({kind = "cancel"}), "sheet-cancel"))
	end
	return ui.stack(rows)
end

return ui.root({
	id = "window",
	render = function(window: heiko.Window, navigation: heiko.Navigation, _body: heiko.Piece)
		local form = window.issue_form
		if not form then
			local detail = window.issue_detail
			if detail and detail.can_edit then
				return ui.stack({
					ui.button(
						"Edit",
						navigation.issue_detail({ kind = "open_edit", project = detail.project, issue = detail.issue }),
						"issue-edit"
					),
				})
			end
			return ui.stack({})
		end
		return ui.window(ui.button("Open issue sheet", navigation.open_overlay("issue-sheet"), "sheet-trigger"), {
			ui.overlay({
				id = "issue-sheet",
				anchor = "sheet-trigger",
				label = "Issue editor sheet",
				kind = "sheet",
				content = sheet(form, navigation),
			}),
		})
	end,
})
