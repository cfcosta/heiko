--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

type View = {
	step: "welcome" | "scan" | "address" | "paired" | "unreachable",
	has_native_controls: boolean,
	can_back: boolean,
	can_cancel: boolean,
}

local function render(data: View, window: heiko.Window, children: heiko.RootChildren): heiko.Piece
	local step = data.step

	local heading: string
	local body_items: { heiko.Piece } = {}
	local footer_actions: { heiko.Piece } = {}
	local native = if data.has_native_controls then children["native/pairing-controls"] else nil

	if step == "welcome" then
		heading = "Pair with your computer"
		table.insert(
			body_items,
			ui.text("Scan the QR code from heiko on your computer or enter its address to connect.")
		)
		table.insert(
			footer_actions,
			kit.style(
				kit.button("Scan QR code", kit.dispatch({ kind = "pair_flow_scan" }), "scan", "primary"),
				{ accessible_name = "Scan QR code" }
			)
		)
		table.insert(
			footer_actions,
			kit.style(
				kit.button("Enter address", kit.dispatch({ kind = "pair_flow_address" }), "address", "secondary"),
				{ accessible_name = "Enter address" }
			)
		)
	elseif step == "scan" then
		heading = "Scan pairing code"
		table.insert(
			body_items,
			kit.stack({
				kit.body("Point the camera at the code on your computer"),
				kit.caption("Open Phones in heiko on your computer to show the QR code."),
			}, "small")
		)
		if native then
			table.insert(body_items, native)
		end
		table.insert(
			body_items,
			kit.caption("The code works once and expires in a few minutes. If the certificate doesn't match, heiko stops here and tells you.")
		)
		table.insert(
			footer_actions,
			kit.style(
				kit.button("Enter address instead", kit.dispatch({ kind = "pair_flow_address" }), "address", "ghost"),
				{ accessible_name = "Enter address instead" }
			)
		)
	elseif step == "address" then
		heading = "Enter computer address"
		if native then
			table.insert(body_items, native)
		end
	elseif step == "paired" then
		heading = "Paired"
		table.insert(
			body_items,
			kit.stack({
				kit.style(kit.body("Connected to your computer"), { mark = "done" }),
				kit.caption("Your workspaces and conversations will stay in sync."),
			}, "small")
		)
		if native then
			table.insert(body_items, native)
		end
		table.insert(
			footer_actions,
			kit.style(
				kit.button("Done", kit.dispatch({ kind = "pair_flow_done" }), "done", "primary"),
				{ accessible_name = "Done" }
			)
		)
	else
		heading = "Computer unreachable"
		if native then
			table.insert(body_items, native)
		else
			table.insert(
				body_items,
				kit.style(kit.body("Check that heiko is running on your computer and try again."), { mark = "failed" })
			)
		end
		table.insert(
			footer_actions,
			kit.style(
				kit.button("Enter address", kit.dispatch({ kind = "pair_flow_address" }), "address", "secondary"),
				{ accessible_name = "Enter address" }
			)
		)
	end

	local header_row_items: { heiko.Piece } = {}
	if data.can_back then
		table.insert(
			header_row_items,
			kit.style(
				kit.button("Back", kit.dispatch({ kind = "pair_flow_back" }), "back", "ghost"),
				{ icon = "back", accessible_name = "Back" }
			)
		)
	end
	table.insert(header_row_items, kit.grow(kit.heading(heading)))
	if data.can_cancel then
		table.insert(
			header_row_items,
			kit.style(
				kit.button("Cancel", kit.dispatch({ kind = "pair_flow_cancel" }), "cancel", "ghost"),
				{ accessible_name = "Cancel" }
			)
		)
	end

	local header = kit.action_row(header_row_items)
	local body = kit.stack(body_items, "normal")

	if window.viewport.width >= 720 then
		-- The actions stay with what they are about. Only a phone keeps
		-- them at the bottom, where the thumb is.
		local page: { heiko.Piece } = { header }
		for _, piece in body_items do
			table.insert(page, piece)
		end
		if #footer_actions > 0 then
			table.insert(page, kit.action_row(footer_actions))
		end
		return ui.style(ui.stack(page), { max_width = 580, spacing = "large" })
	end
	if #footer_actions > 0 then
		return ui.with_header(header, ui.with_footer(body, kit.action_row(footer_actions)))
	end
	return ui.with_header(header, body)
end

return table.freeze({ render = render })
