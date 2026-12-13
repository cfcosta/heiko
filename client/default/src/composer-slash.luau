--!strict
-- Composer slash trigger and suggestion popover rendered from the public
-- ComposerSlashView contract (issue #337).

local heiko = require("heiko")
local ui = heiko.ui

export type SlashOwner = {
	read package: string,
	read plugin: string?,
}

export type SlashItem = {
	read name: string,
	read hint: string,
	read summary: string,
	read owner: SlashOwner,
	read popover_mount: string?,
}

export type SlashView = {
	read revision: string,
	read open: boolean,
	read active_index: number?,
	read items: { read [number]: SlashItem },
	read provider_popover_mount: string?,
}

export type SlashAction =
	| { read kind: "toggle" }
	| { read kind: "dismiss" }
	| { read kind: "select", read name: string }

export type Rendered = {
	trigger: heiko.Piece,
	popover: heiko.Piece?,
}

local function command_key(name: string): string
	local stripped = string.gsub(name, "^/", "")
	return "slash-" .. stripped
end

local function render_trigger(view: SlashView, bind: (SlashAction) -> heiko.Action): heiko.Piece
	return ui.style(ui.button("/", bind({ kind = "toggle" }), "composer-slash-btn"), {
		accessible_name = "Slash commands",
		selected = view.open,
	})
end

local function render_popover(
	view: SlashView,
	bind: (SlashAction) -> heiko.Action,
	children: { [string]: heiko.Piece }?
): heiko.Piece?
	-- Keep provider-owned popovers under their original plugin owner via the sealed mount.
	if view.provider_popover_mount ~= nil and children ~= nil then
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
			ui.button(item.hint, bind({ kind = "select", name = item.name }), command_key(item.name)),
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
	view: SlashView,
	bind: (SlashAction) -> heiko.Action,
	children: { [string]: heiko.Piece }?
): Rendered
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
