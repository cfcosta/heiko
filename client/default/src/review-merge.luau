--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render(
	view: heiko.ReviewMerge,
	_window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece?
	if view.state == "unavailable" then
		return nil
	end

	local items: { heiko.Piece } = {}

	if view.state == "merging" then
		table.insert(
			items,
			ui.style(ui.text("Merging..."), { text = "caption", tone = "info" })
		)
	elseif view.state == "merged" then
		local outcome = view.outcome or "Merged pull request"
		table.insert(
			items,
			ui.style(ui.text(outcome), { text = "caption", tone = "good" })
		)
	elseif view.state == "failed" then
		table.insert(
			items,
			ui.style(ui.text("Merge failed"), { text = "caption", tone = "bad" })
		)
		if view.error and view.error ~= "" then
			table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
		end
		if view.can_merge and view.can_retry then
			table.insert(
				items,
				ui.button(
					view.label,
					nav.review_merge({
						kind = "merge",
						run = view.run,
						revisions = view.revisions,
						confirmed = true,
					}),
					"ship-merge"
				)
			)
		end
	elseif view.state == "ready" and view.can_merge then
		table.insert(
			items,
			ui.button(
				view.label,
				nav.review_merge({
					kind = "merge",
					run = view.run,
					revisions = view.revisions,
					confirmed = true,
				}),
				"ship-merge"
			)
		)
	end

	if #items == 0 then
		return nil
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({ render = render })
