--!strict
-- Composer slash trigger and suggestion popover rendered from the public
-- ComposerSlashView contract (issue #337).

local heiko = require("@heiko")
local ui = heiko.ui

export type SlashOwner = {
	package: string,
	plugin: string?,
}

export type SlashItem = {
	name: string,
	hint: string,
	summary: string,
	owner: SlashOwner,
	popover_mount: string?,
}

export type SlashView = {
	revision: string,
	open: boolean,
	active_index: number?,
	items: { [number]: SlashItem },
	provider_popover_mount: string?,
}

export type Rendered = {
	trigger: heiko.Piece,
	popover: heiko.Piece?,
}

local function command_key(name: string): string
	local stripped = string.gsub(name, "^/", "")
	return "slash-" .. stripped
end

local function render_trigger(view: any, _bind: any?): heiko.Piece
	return ui.style(ui.button("/", { kind = "composer_slash_toggle" }, "composer-slash-btn"), {
		accessible_name = "Slash commands",
		selected = view.open,
	})
end

local function render_popover(
	view: any,
	_bind: any?,
	children: { [string]: heiko.Piece }?
): heiko.Piece?
	-- Keep provider-owned popovers under their original plugin owner via the sealed mount.
	if type(view.provider_popover_mount) == "string" and #view.provider_popover_mount > 0 and children ~= nil then
		local mounted = children[view.provider_popover_mount]
		if mounted ~= nil then
			return ui.style(ui.stack({ mounted }), {
				spacing = "small",
			})
		end
	end

	if not view.open or #view.items == 0 then
		return nil
	end

	local rows: { heiko.Piece } = {}
	for i, item in view.items do
		local is_active = if view.active_index ~= nil then (i - 1) == view.active_index else i == 1
		local btn = ui.style(
			ui.button(item.hint, { kind = "composer_slash_select", name = item.name }, command_key(item.name)),
			{
				accessible_name = item.name,
				selected = is_active,
			}
		)
		local summary = ui.style(ui.text(item.summary), {
			text = "caption",
		})
		table.insert(rows, ui.row({ btn, summary }))
	end

	return ui.style(ui.stack(rows), {
		spacing = "small",
	})
end

local function render(
	view_arg: any,
	bind: any?,
	children: { [string]: heiko.Piece }?,
	window: any?
): Rendered
	local view = if window and window.state and window.state.composer_slash ~= nil
		then window.state.composer_slash
		else view_arg
	return {
		trigger = render_trigger(view, bind),
		popover = render_popover(view, bind, children),
	}
end

return table.freeze({
	command_key = command_key,
	render_trigger = render_trigger,
	render_popover = render_popover,
	render = render,
})
