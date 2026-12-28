--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local function render_row(row: heiko.DirenvRepoSetting, direnv_available: boolean): heiko.Piece
	if not direnv_available then
		return kit.stack({
			kit.body(row.label),
			kit.caption("direnv is not installed.", "neutral"),
		}, "small")
	end

	local button_label = if row.enabled then "✓ Load .envrc" else "Load .envrc"
	local state_word = if row.enabled == nil then "ask first" elseif row.enabled then "enabled" else "disabled"
	local toggle = ui.style(
		ui.button(
			button_label,
			kit.dispatch({
				kind = "direnv_settings_toggle_repo",
				repo_id = row.repo_id,
				load = not row.enabled,
			}),
			"direnv-settings-repo-" .. row.repo_id
		),
		{
			selected = row.enabled == true,
			accessible_name = row.label .. ": " .. state_word,
		}
	)

	return kit.setting_row({
		title = row.label,
		description = if row.enabled == nil
			then "Ask before loading .envrc."
			elseif row.enabled then "Load .envrc in all your changes."
			else "Run commands without .envrc.",
		control = toggle,
		compact = true,
	})
end

local function render(
	data: heiko.DirenvSettings,
	_window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren?
): heiko.Piece
	local header = kit.heading("direnv")

	local items: { heiko.Piece } = {}
	if #data.rows == 0 then
		table.insert(items, kit.body("No repositories are registered.", "neutral"))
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

	return ui.with_header(header, kit.stack(items, "normal"))
end

return table.freeze({ render = render })
