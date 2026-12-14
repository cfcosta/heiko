--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_write_button(view: heiko.PluginChats, nav: heiko.Navigation): heiko.Piece?
	if view.can_write_plugin and view.workspace_available then
		return ui.button(
			"Write a plugin",
			nav.plugin_chats({ kind = "write_plugin" }),
			"plugin-chats-write"
		)
	end
	if view.notice and view.notice ~= "" then
		return ui.style(ui.text(view.notice), { text = "caption", tone = "warn" })
	end
	return nil
end

local function render_scopes(
	view: heiko.PluginChats,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece?
	local entry = view.entry
	if not entry or entry == "" or #view.scopes == 0 then
		return nil
	end

	local buttons: { heiko.Piece } = {}
	for _, scope in view.scopes do
		local key = if scope.id == ""
			then "plugin-scope-everywhere"
			else "plugin-scope-" .. scope.id
		local btn = ui.style(
			ui.button(
				scope.label,
				nav.plugin_chats({
					kind = "select_scope",
					entry = entry,
					project_id = scope.id,
				}),
				key
			),
			{
				selected = scope.selected,
				accessible_name = scope.label,
			}
		)
		table.insert(buttons, btn)
	end

	local picker = if compact
		then ui.style(ui.stack(buttons), { spacing = "small" })
		else ui.style(ui.row(buttons), { spacing = "small" })

	return ui.style(
		ui.stack({
			ui.style(ui.text("Applies to"), { text = "caption" }),
			picker,
		}),
		{ spacing = "small" }
	)
end

local function render_chats(
	view: heiko.PluginChats,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local heading = if #view.chats > 0
		then string.format("Chats (%d)", #view.chats)
		else "Chats"
	local items: { heiko.Piece } = {
		ui.style(ui.text(heading), { text = "caption" }),
	}

	if #view.chats == 0 then
		table.insert(items, ui.style(ui.text("None yet."), { text = "caption" }))
	else
		for _, chat in view.chats do
			local open_btn = ui.style(
				ui.button(
					chat.title,
					nav.plugin_chats({
						kind = "open_chat",
						run_id = chat.run_id,
					}),
					"plugin-chat-" .. chat.run_id
				),
				{ accessible_name = "Open " .. chat.title }
			)
			local state_text = if chat.live then "working" else "done"
			local state_tone: "info" | "neutral" = if chat.live then "info" else "neutral"
			local badge = ui.style(
				ui.text(state_text),
				{ text = "caption", tone = state_tone }
			)
			local row = if compact
				then ui.style(ui.stack({ open_btn, badge }), { spacing = "none" })
				else ui.style(ui.row({ open_btn, badge }), { spacing = "small" })
			table.insert(items, row)
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_overview(
	view: heiko.PluginChats,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local sections: { heiko.Piece } = {}
	local write_piece = render_write_button(view, nav)
	if write_piece then
		table.insert(sections, write_piece)
	end
	table.insert(sections, render_chats(view, compact, nav))
	return ui.style(ui.stack(sections), { spacing = "normal" })
end

local function render(
	view: heiko.PluginChats,
	window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece?
	local compact = window.viewport.width < 720
	if view.entry and view.entry ~= "" then
		return render_scopes(view, compact, nav)
	end
	return render_overview(view, compact, nav)
end

return table.freeze({
	render = render,
	render_overview = render_overview,
	render_scopes = render_scopes,
	render_chats = render_chats,
	render_write_button = render_write_button,
})
