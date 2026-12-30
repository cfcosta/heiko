--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

local SECRET_ENTRY_SLOT = "native/agent-keys-entry"

type SecretRow = {
	name: string,
	is_set: boolean,
	save: "ready" | "pending" | "failed",
}

type View = {
	agent: string,
	agent_name: string,
	placement: "full_page" | "inspector_preview",
	secrets: { SecretRow },
	offline_reason: string?,
	has_entry_slot: boolean,
}

local function status_badge(secret: SecretRow): heiko.Piece?
	if secret.save == "failed" then
		return ui.badge("Save failed", true)
	end
	if secret.save == "pending" then
		return ui.badge("Pending", false)
	end
	if secret.is_set then
		return nil
	end
	return ui.badge("Missing", true)
end

local function render_secret_row(secret: SecretRow, view: View, compact: boolean): heiko.Piece
	local lead_items: { heiko.Piece } = {}
	local badge = status_badge(secret)
	if badge then
		table.insert(lead_items, badge)
	end
	table.insert(lead_items, kit.body(secret.name))
	local lead = ui.style(
		ui.row(lead_items),
		{ spacing = "small" }
	)

	local actions: { heiko.Piece } = {}
	if not view.offline_reason and secret.save ~= "pending" then
		local set_label = if secret.is_set then "Replace" else "Set"
		table.insert(
			actions,
			ui.button(
				set_label,
				kit.dispatch({
					kind = "agent_keys_begin",
					agent = view.agent,
					intent = { kind = if secret.is_set then "replace" else "add", name = secret.name },
				}),
				"agent-key-set-" .. secret.name
			)
		)
		if secret.is_set then
			table.insert(
				actions,
				ui.button(
					"Remove",
					kit.dispatch({
						kind = "agent_keys_begin",
						agent = view.agent,
						intent = { kind = "remove", name = secret.name },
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
				kit.row(actions, "small"),
			}),
			{ spacing = "small" }
		)
	end
	return ui.style(
		ui.row({
			lead,
			kit.row(actions, "small"),
		}),
		{ spacing = "normal" }
	)
end

local function render_body(view: View, compact: boolean, children: heiko.RootChildren): heiko.Piece
	local items: { heiko.Piece } = {}

	local offline = view.offline_reason
	if offline then
		table.insert(items, kit.caption(offline, "warn"))
	end

	if #view.secrets == 0 then
		table.insert(items, kit.caption("No keys needed yet.", "neutral"))
	else
		for _, secret in view.secrets do
			table.insert(items, render_secret_row(secret, view, compact))
		end
	end

	if not offline and not view.has_entry_slot then
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.button(
						"Add key",
						kit.dispatch({ kind = "agent_keys_begin", agent = view.agent, intent = { kind = "new" } }),
						"agent-keys-add"
					),
				}),
				{ spacing = "small" }
			)
		)
	end

	if not offline and view.has_entry_slot then
		local slot = children[SECRET_ENTRY_SLOT]
		if slot then
			table.insert(items, slot)
		end
	end

	return kit.stack(items, "normal")
end

local function render_preview(view: View, children: heiko.RootChildren): heiko.Piece
	local head_items: { heiko.Piece } = {
		kit.heading("Keys"),
	}
	if #view.secrets > 0 then
		table.insert(head_items, ui.badge(tostring(#view.secrets), false))
	end
	table.insert(
		head_items,
		ui.button(
			"Manage keys",
			kit.dispatch({ kind = "agent_section_open", section = "keys", agent = view.agent }),
			"agent-keys-open-full"
		)
	)
	return ui.style(
		ui.stack({
			kit.row(head_items, "small"),
			render_body(view, true, children),
		}),
		{ spacing = "normal" }
	)
end

local function render(
	view: View,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	if view.placement == "inspector_preview" then
		return render_preview(view, children)
	end
	local compact = window.viewport.width < 720
	local head_items: { heiko.Piece } = {
		ui.button(
			"Back",
			kit.dispatch({ kind = "agent_section_back", section = "keys", agent = view.agent }),
			"agent-keys-back"
		),
		kit.heading(view.agent_name .. " / Keys"),
	}
	if #view.secrets > 0 then
		table.insert(head_items, ui.badge(tostring(#view.secrets), false))
	end
	local header = if compact then kit.stack(head_items, "small") else kit.row(head_items, "normal")
	return ui.with_header(header, render_body(view, compact, children))
end

return table.freeze({
	render = render,
})
