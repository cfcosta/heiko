--!strict

local heiko = require("heiko")
local ui = heiko.ui

local SECRET_ENTRY_SLOT = "native/agent-keys-entry"

local function status_badge(secret: heiko.AgentSecretRow): heiko.Piece
	if secret.pending then
		return ui.badge("Pending", false)
	end
	if secret.is_set then
		return ui.badge("Set", false)
	end
	return ui.badge("Missing", true)
end

local function render_secret_row(
	secret: heiko.AgentSecretRow,
	can_manage: boolean,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local lead = ui.style(
		ui.row({
			status_badge(secret),
			ui.style(ui.text(secret.name), { text = "body" }),
		}),
		{ spacing = "small" }
	)

	local actions: { heiko.Piece } = {}
	if can_manage and not secret.pending then
		local set_label = if secret.is_set then "Replace" else "Set"
		table.insert(
			actions,
			ui.button(
				set_label,
				nav.agent_keys({
					kind = "begin_set",
					agent = secret.agent,
					name = secret.name,
				}),
				"agent-key-set-" .. secret.name
			)
		)
		if secret.is_set then
			table.insert(
				actions,
				ui.button(
					"Remove",
					nav.agent_keys({
						kind = "request_remove",
						agent = secret.agent,
						name = secret.name,
					}),
					"agent-key-remove-" .. secret.name
				)
			)
		end
	end

	if #actions == 0 then
		return lead
	end
	if compact then
		return ui.style(
			ui.stack({
				lead,
				ui.style(ui.row(actions), { spacing = "small" }),
			}),
			{ spacing = "small" }
		)
	end
	return ui.style(
		ui.row({
			lead,
			ui.style(ui.row(actions), { spacing = "small" }),
		}),
		{ spacing = "normal" }
	)
end

local function render_body(
	view: heiko.AgentKeys,
	compact: boolean,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local items: { heiko.Piece } = {}

	if view.offline_reason and view.offline_reason ~= "" then
		table.insert(
			items,
			ui.style(ui.text(view.offline_reason), { text = "caption", tone = "warn" })
		)
	end

	if #view.secrets == 0 then
		table.insert(
			items,
			ui.style(ui.text("No keys needed yet."), { text = "caption", tone = "neutral" })
		)
	else
		for _, secret in view.secrets do
			table.insert(items, render_secret_row(secret, view.can_manage, compact, nav))
		end
	end

	if view.can_manage and not view.has_entry_slot then
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.button(
						"Add key",
						nav.agent_keys({ kind = "begin_set", agent = view.agent }),
						"agent-keys-add"
					),
				}),
				{ spacing = "small" }
			)
		)
	end

	if view.can_manage and view.has_entry_slot then
		local slot = children[SECRET_ENTRY_SLOT]
		if slot then
			table.insert(items, slot)
		end
	end

	return ui.style(ui.stack(items), { spacing = "normal" })
end

local function render_preview(
	view: heiko.AgentKeys,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local head_items: { heiko.Piece } = {
		ui.style(ui.text("Keys"), { text = "heading" }),
	}
	if #view.secrets > 0 then
		table.insert(head_items, ui.badge(tostring(#view.secrets), false))
	end
	if view.project_id ~= "" then
		table.insert(
			head_items,
			ui.button(
				"Manage keys",
				nav.agent_keys({ kind = "open_full", project_id = view.project_id }),
				"agent-keys-open-full"
			)
		)
	end
	return ui.style(
		ui.stack({
			ui.style(ui.row(head_items), { spacing = "small" }),
			render_body(view, compact, nav, children),
		}),
		{ spacing = "normal" }
	)
end

local function render(
	view: heiko.AgentKeys,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	if view.placement == "inspector_preview" then
		return render_preview(view, window, nav, children)
	end
	local compact = window.viewport.width < 720
	local head_items: { heiko.Piece } = {
		ui.button("Back", nav.agent_keys({ kind = "back" }), "agent-keys-back"),
		ui.style(ui.text(view.agent .. " / Keys"), { text = "heading" }),
	}
	if #view.secrets > 0 then
		table.insert(head_items, ui.badge(tostring(#view.secrets), false))
	end
	local header = if compact
		then ui.style(ui.stack(head_items), { spacing = "small" })
		else ui.style(ui.row(head_items), { spacing = "normal" })
	return ui.with_header(header, render_body(view, compact, nav, children))
end

return table.freeze({
	render = render,
	render_preview = render_preview,
})
