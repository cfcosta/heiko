--!strict
-- Revision-pinned Send and Save controls for one composer (issue #339).

local heiko = require("heiko")
local ui = heiko.ui

export type ComposerSubmitMode = "new_run" | "run" | "preview"

export type ComposerSubmitSaveState =
	{ kind: "hidden" }
	| { kind: "ready" }
	| { kind: "saving", request: string }
	| { kind: "failed", error: string, can_restore: boolean }

export type ComposerSubmit = {
	mode: ComposerSubmitMode,
	project: string,
	target_run: string?,
	draft_key: string,
	draft_version: string,
	revision: string,
	can_send: boolean,
	send_label: string,
	offline_blocked: boolean,
	ime_or_menu_owns_enter: boolean,
	attachment_count: number,
	selected_issue: string?,
	model_id: string,
	save_state: ComposerSubmitSaveState,
}

local function render_save_button(view: any, _bind: any?): heiko.Piece?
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
				{
					kind = "composer_submit_retry_save",
					draft_key = view.draft_key,
					draft_version = view.draft_version,
				},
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
			{
				kind = "composer_submit_save",
				draft_key = view.draft_key,
				draft_version = view.draft_version,
			},
			"composer-save-later"
		),
		{
			accessible_name = "Save for later",
		}
	)
end

local function render_send_button(view: any, _bind: any?): heiko.Piece
	if view.can_send and not view.offline_blocked and not view.ime_or_menu_owns_enter then
		return ui.style(
			ui.button(
				view.send_label,
				{
					kind = "composer_submit_send",
					draft_key = view.draft_key,
					draft_version = view.draft_version,
				},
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

local function render_save_recovery(view: any, _bind: any?): heiko.Piece?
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
					{
						kind = "composer_submit_restore_saved_draft",
						draft_key = view.draft_key,
					},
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
				{
					kind = "composer_submit_dismiss_save",
					draft_key = view.draft_key,
				},
				"composer-save-dismiss"
			),
			{
				accessible_name = "Dismiss",
			}
		)
	)
	return ui.style(ui.row(items), { spacing = "small" })
end

local function render(view_arg: any, bind: any?, compact: boolean, window: any?): heiko.Piece
	local view = if window and window.state and window.state.composer_submit ~= nil
		then window.state.composer_submit
		else view_arg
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
