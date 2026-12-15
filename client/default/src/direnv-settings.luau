--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_row(
	row: heiko.DirenvRepoSetting,
	direnv_available: boolean
): heiko.Piece
	if not direnv_available then
		return ui.style(
			ui.stack({
				ui.style(ui.text(row.label), { text = "body" }),
				ui.style(ui.text("direnv is not installed."), { text = "caption", tone = "neutral" }),
			}),
			{ spacing = "small" }
		)
	end

	local button_label = if row.enabled then "✓ Load .envrc" else "Load .envrc"
	local state_word = if row.enabled then "enabled" else "disabled"
	local toggle = ui.style(
		ui.button(
			button_label,
			{
				kind = "direnv_settings_toggle_repo",
				project_id = row.project_id,
				repo_id = row.repo_id,
				load = not row.enabled,
				content_digest = row.content_digest,
			},
			"direnv-settings-repo-" .. row.project_id .. "-" .. row.repo_id
		),
		{
			selected = row.enabled,
			accessible_name = row.label .. ": " .. state_word,
		}
	)

	return ui.style(
		ui.stack({
			ui.style(ui.text(row.label), { text = "body" }),
			toggle,
			ui.style(ui.text("Load its .envrc for agent commands."), { text = "caption", tone = "neutral" }),
		}),
		{ spacing = "small" }
	)
end

local function render(
	view: heiko.DirenvSettings,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren?
): heiko.Piece
	local data: any = if window ~= nil and (window :: any).state ~= nil and (window :: any).state.direnv_settings ~= nil
		then (window :: any).state.direnv_settings
		else view
	local header = ui.style(ui.text("direnv"), { text = "heading" })

	local items: { heiko.Piece } = {}
	if #data.rows == 0 then
		table.insert(
			items,
			ui.style(ui.text("No repository has an .envrc."), { text = "body", tone = "neutral" })
		)
	else
		for _, row in data.rows do
			table.insert(items, render_row(row, data.direnv_available))
		end
	end

	if data.has_review_slot and children then
		local review = children["native/direnv-review"]
		if review then
			table.insert(items, review)
		end
	end

	return ui.with_header(header, ui.style(ui.stack(items), { spacing = "normal" }))
end

return table.freeze({ render = render })
