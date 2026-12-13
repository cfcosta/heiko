--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render(
	view: heiko.ReviewOpen,
	_window: heiko.Window,
	nav: heiko.Navigation
): heiko.Piece?
	if view.state == "unavailable" then
		return nil
	end

	local items: { heiko.Piece } = {}

	if view.state == "opening" then
		table.insert(
			items,
			ui.style(ui.text("Opening pull request..."), { text = "caption", tone = "info" })
		)
	elseif view.state == "opened" then
		local outcome = view.outcome or "Opened pull request"
		table.insert(
			items,
			ui.style(ui.text(outcome), { text = "caption", tone = "good" })
		)
	elseif view.state == "failed" then
		table.insert(
			items,
			ui.style(ui.text("Open failed"), { text = "caption", tone = "bad" })
		)
		if view.error and view.error ~= "" then
			table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
		end
		if view.can_open and view.can_retry then
			table.insert(
				items,
				ui.button(
					view.label,
					nav.review_open({
						kind = "open",
						run = view.run,
						proposal_version = view.proposal_version,
						repos = view.repos,
						confirmed = true,
					}),
					"ship-open"
				)
			)
		end
	elseif view.state == "ready" and view.can_open then
		table.insert(
			items,
			ui.button(
				view.label,
				nav.review_open({
					kind = "open",
					run = view.run,
					proposal_version = view.proposal_version,
					repos = view.repos,
					confirmed = true,
				}),
				"ship-open"
			)
		)
	end

	if #items == 0 then
		return nil
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

return table.freeze({ render = render })
