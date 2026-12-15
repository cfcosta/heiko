--!strict

local heiko = require("heiko")
local ui = heiko.ui

local REVIEW_SLOT = "native/direnv-review"

local function render_banner(
	view: heiko.DirenvContributions,
	_nav: heiko.Navigation
): heiko.Piece?
	local banner = view.banner
	if banner.kind == "none" then
		return nil
	end
	if banner.kind == "loading" then
		return ui.style(
			ui.row({
				ui.style(ui.text("Loading .envrc"), { text = "body", tone = "info" }),
				ui.style(ui.text("commands wait for it"), { text = "caption" }),
			}),
			{ spacing = "small" }
		)
	end
	if banner.kind == "failed" then
		local items: { heiko.Piece } = {
			ui.style(
				ui.row({
					ui.style(ui.text(".envrc did not load"), { text = "body", tone = "bad" }),
					ui.style(ui.text(banner.exit_code), { text = "caption", tone = "bad" }),
					ui.button(
						"Try again",
						{
							kind = "direnv_contributions_reload",
							run_id = banner.run_id,
						},
						"direnv-reload"
					),
				}),
				{ spacing = "small" }
			),
		}
		if type(banner.output_preview) == "string" and #banner.output_preview > 0 then
			table.insert(items, ui.style(ui.text(banner.output_preview), { text = "caption" }))
		end
		table.insert(items, ui.style(ui.text("commands run without it"), { text = "caption" }))
		return ui.style(ui.stack(items), { spacing = "small" })
	end
	return nil
end

local function render_composer(
	view: heiko.DirenvContributions,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece?
	local pending = view.composer_pending
	if pending == nil then
		return nil
	end
	if view.has_review_slot then
		local slot = children[REVIEW_SLOT]
		if slot ~= nil then
			return slot
		end
	end
	return ui.style(
		ui.stack({
			ui.style(ui.text(pending.repo .. "'s .envrc asks to load"), { text = "body" }),
			ui.button(
				"Review .envrc",
				{
					kind = "direnv_contributions_open_review",
					project_id = pending.project_id,
					repo = pending.repo,
					content_digest = pending.content_digest,
				},
				"direnv-composer-review"
			),
		}),
		{ spacing = "small" }
	)
end

local function render_inbox(
	view: heiko.DirenvContributions,
	_nav: heiko.Navigation,
	children: heiko.RootChildren,
	skip_review_slot: boolean?
): heiko.Piece?
	if #view.inbox_pending == 0 then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, pending in view.inbox_pending do
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.style(ui.text("direnv"), { text = "caption" }),
					ui.style(ui.text(pending.repo .. "'s .envrc asks to load"), { text = "body" }),
					ui.button(
						"Review .envrc",
						{
							kind = "direnv_contributions_open_review",
							project_id = pending.project_id,
							repo = pending.repo,
							content_digest = pending.content_digest,
						},
						"direnv-inbox-review-" .. pending.repo
					),
				}),
				{ spacing = "small" }
			)
		)
	end
	if view.has_review_slot and not skip_review_slot then
		local slot = children[REVIEW_SLOT]
		if slot ~= nil then
			table.insert(items, slot)
		end
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_project_menu(
	view: heiko.DirenvContributions,
	_nav: heiko.Navigation
): heiko.Piece?
	if view.menu_project == nil or #view.menu_repos == 0 then
		return nil
	end
	if not view.direnv_installed then
		return ui.style(
			ui.stack({
				ui.style(ui.text("Load .envrc for agent commands"), { text = "body" }),
				ui.style(ui.text("direnv is not installed"), { text = "caption" }),
			}),
			{ spacing = "small" }
		)
	end
	local items: { heiko.Piece } = {
		ui.style(ui.text("Load .envrc for agent commands"), { text = "caption" }),
	}
	for _, entry in view.menu_repos do
		local state_label = if entry.enabled then "On" else "Off"
		local btn = ui.button(
			entry.repo .. " (" .. state_label .. ")",
			{
				kind = "direnv_contributions_toggle_menu_repo",
				project_id = entry.project_id,
				repo = entry.repo,
				load = not entry.enabled,
			},
			"direnv-menu-toggle-" .. entry.repo
		)
		table.insert(items, ui.style(btn, { selected = entry.enabled }))
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	view: heiko.DirenvContributions,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece?
	local items: { heiko.Piece } = {}
	local banner = render_banner(view, nav)
	if banner ~= nil then
		table.insert(items, banner)
	end
	local composer = render_composer(view, nav, children)
	if composer ~= nil then
		table.insert(items, composer)
	end
	local inbox = render_inbox(view, nav, children, composer ~= nil)
	if inbox ~= nil then
		table.insert(items, inbox)
	end
	local menu = render_project_menu(view, nav)
	if menu ~= nil then
		table.insert(items, menu)
	end
	if #items == 0 then
		return nil
	end
	return ui.style(ui.stack(items), { spacing = "normal" })
end

return table.freeze({
	REVIEW_SLOT = REVIEW_SLOT,
	render_banner = render_banner,
	render_composer = render_composer,
	render_inbox = render_inbox,
	render_project_menu = render_project_menu,
	render = render,
})
