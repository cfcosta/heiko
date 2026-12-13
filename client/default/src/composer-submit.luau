--!strict
-- Revision-pinned Send and Save controls for one composer (issue #339).

local heiko = require("heiko")
local ui = heiko.ui

export type ComposerSubmitMode = "new_run" | "run" | "preview"

export type ComposerSubmitSaveState =
	| { read kind: "hidden" }
	| { read kind: "ready" }
	| { read kind: "saving", read request: string }
	| { read kind: "failed", read error: string, read can_restore: boolean }

export type ComposerSubmit = {
	read mode: ComposerSubmitMode,
	read project: string,
	read target_run: string?,
	read draft_key: string,
	read draft_version: string,
	read revision: string,
	read can_send: boolean,
	read send_label: string,
	read offline_blocked: boolean,
	read ime_or_menu_owns_enter: boolean,
	read attachment_count: number,
	read selected_issue: string?,
	read model_id: string,
	read save_state: ComposerSubmitSaveState,
}

export type ComposerSubmitAction =
	| {
		read kind: "send",
		read draft_key: string,
		read draft_version: string,
		read revision: string,
	}
	| {
		read kind: "save",
		read draft_key: string,
		read draft_version: string,
		read revision: string,
	}
	| {
		read kind: "retry_save",
		read draft_key: string,
		read draft_version: string,
		read revision: string,
	}
	| {
		read kind: "restore_saved_draft",
		read draft_key: string,
		read revision: string,
	}
	| {
		read kind: "dismiss_save",
		read draft_key: string,
		read revision: string,
	}

type BindAction = (action: ComposerSubmitAction) -> heiko.Action

local function render_save_button(view: ComposerSubmit, bind: BindAction): heiko.Piece?
	local save = view.save_state
	if save.kind == "hidden" then
		return nil
	end
	if save.kind == "saving" then
		return ui.style({
			piece = "text",
			key = "composer-save-later",
			text = "Saving…",
		}, {
			text = "caption",
		})
	end
	if save.kind == "failed" then
		if view.offline_blocked or view.ime_or_menu_owns_enter then
			return ui.style({
				piece = "text",
				key = "composer-save-later",
				text = "Retry save",
			}, {
				text = "caption",
			})
		end
		return ui.style(
			ui.button(
				"Retry save",
				bind({
					kind = "retry_save",
					draft_key = view.draft_key,
					draft_version = view.draft_version,
					revision = view.revision,
				}),
				"composer-save-later"
			),
			{
				accessible_name = "Retry save",
			}
		)
	end
	-- Ready
	if view.offline_blocked or view.ime_or_menu_owns_enter then
		return ui.style({
			piece = "text",
			key = "composer-save-later",
			text = "Save for later",
		}, {
			text = "caption",
		})
	end
	return ui.style(
		ui.button(
			"Save for later",
			bind({
				kind = "save",
				draft_key = view.draft_key,
				draft_version = view.draft_version,
				revision = view.revision,
			}),
			"composer-save-later"
		),
		{
			accessible_name = "Save for later",
		}
	)
end

local function render_send_button(view: ComposerSubmit, bind: BindAction): heiko.Piece
	if view.can_send and not view.offline_blocked and not view.ime_or_menu_owns_enter then
		return ui.style(
			ui.button(
				view.send_label,
				bind({
					kind = "send",
					draft_key = view.draft_key,
					draft_version = view.draft_version,
					revision = view.revision,
				}),
				"composer-submit"
			),
			{
				accessible_name = view.send_label,
			}
		)
	end
	return ui.style({
		piece = "text",
		key = "composer-submit",
		text = view.send_label,
	}, {
		text = "caption",
	})
end

local function render_save_recovery(view: ComposerSubmit, bind: BindAction): heiko.Piece?
	local save = view.save_state
	if save.kind ~= "failed" then
		return nil
	end
	local items: { heiko.Piece } = {
		ui.style(ui.text(save.error), {
			text = "caption",
		}),
	}
	if save.can_restore then
		table.insert(
			items,
			ui.style(
				ui.button(
					"Restore submitted draft",
					bind({
						kind = "restore_saved_draft",
						draft_key = view.draft_key,
						revision = view.revision,
					}),
					"composer-save-restore"
				),
				{
					accessible_name = "Restore submitted draft",
				}
			)
		)
	end
	table.insert(
		items,
		ui.style(
			ui.button(
				"Dismiss",
				bind({
					kind = "dismiss_save",
					draft_key = view.draft_key,
					revision = view.revision,
				}),
				"composer-save-dismiss"
			),
			{
				accessible_name = "Dismiss",
			}
		)
	)
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view: ComposerSubmit, bind: BindAction, compact: boolean): heiko.Piece
	local spacing: "small" | "normal" = if compact or view.mode == "preview" then "small" else "normal"
	local controls: { heiko.Piece } = {}
	local save_btn = render_save_button(view, bind)
	if save_btn ~= nil then
		table.insert(controls, save_btn)
	end
	table.insert(controls, render_send_button(view, bind))
	local action_row = ui.style(ui.row(controls), { spacing = spacing })

	local recovery = render_save_recovery(view, bind)
	if recovery ~= nil then
		return ui.style(ui.stack({ recovery, action_row }), { spacing = "small" })
	end
	return action_row
end

return table.freeze({
	render = render,
	render_send_button = render_send_button,
	render_save_button = render_save_button,
	render_save_recovery = render_save_recovery,
})
