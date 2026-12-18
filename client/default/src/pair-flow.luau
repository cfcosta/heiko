--!strict

local heiko = require("heiko")
local kit = require("ui-kit")
local ui = heiko.ui

local function step_row(label: string, mark: string, detail: string?): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.text(label), { text = "body", mark = mark }),
	}
	if detail ~= nil and #detail > 0 then
		table.insert(items, ui.style(ui.text(detail), { text = "caption" }))
	end
	return ui.style(ui.stack(items), { surface = "inset", spacing = "none" })
end

local function render(pair: any, _nav: heiko.Navigation, children: heiko.RootChildren, window: heiko.Window?): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local data: any = if state and state.pair_flow then state.pair_flow else pair
	local step = data.step

	local heading: string
	local body_items: { heiko.Piece } = {}
	local footer_actions: { heiko.Piece } = {}
	local native = if data.has_native_controls then children["native/pairing-controls"] else nil

	if step == "welcome" then
		heading = "Pair with your computer"
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.text("Scan the QR code from heiko on your computer or enter its address to connect."),
				}),
				{ surface = "card", spacing = "small" }
			)
		)
		table.insert(
			footer_actions,
			ui.style(
				ui.button("Scan QR code", kit.dispatch({ kind = "pair_flow_scan" }), "scan"),
				{ variant = "primary", accessible_name = "Scan QR code" }
			)
		)
		table.insert(
			footer_actions,
			ui.style(
				ui.button("Enter address", kit.dispatch({ kind = "pair_flow_address" }), "address"),
				{ variant = "secondary", accessible_name = "Enter address" }
			)
		)
	elseif step == "scan" then
		heading = "Scan pairing code"
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.style(ui.text("Point the camera at the code on your computer"), { text = "body" }),
					ui.style(
						ui.text("Open Phones in heiko on your computer to show the QR code."),
						{ text = "caption" }
					),
				}),
				{ surface = "card", align = "center", spacing = "small" }
			)
		)
		if native then
			table.insert(body_items, native)
		end
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.style(ui.text("Pairing"), { text = "caption" }),
					step_row("Found heiko", "done", "Waiting for QR code on your local network or VPN"),
					step_row("Certificate matches the code", "done", "Verified automatically from the scanned code"),
					step_row("Pairing…", "working", nil),
				}),
				{ spacing = "none" }
			)
		)
		table.insert(
			body_items,
			ui.style(
				ui.text("The code works once and expires in a few minutes. If the certificate doesn't match, heiko stops here and tells you."),
				{ text = "caption" }
			)
		)
		table.insert(
			footer_actions,
			ui.style(
				ui.button("Enter address instead", kit.dispatch({ kind = "pair_flow_address" }), "address"),
				{ variant = "ghost", accessible_name = "Enter address instead" }
			)
		)
	elseif step == "address" then
		heading = "Enter computer address"
		-- `can_back` is false during certificate fingerprint confirmation (`Progress::Compare`).
		if data.can_back then
			table.insert(
				body_items,
				ui.style(ui.text("Type your computer's address and pairing code to connect."), { text = "caption" })
			)
		end
		if native then
			table.insert(body_items, native)
		end
	elseif step == "paired" then
		heading = "Paired"
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.style(ui.text("Connected to your computer"), { text = "body", mark = "done" }),
					ui.style(ui.text("Your runs and inbox will stay in sync."), { text = "caption" }),
				}),
				{ surface = "card", spacing = "small" }
			)
		)
		if native then
			table.insert(body_items, native)
		end
		table.insert(
			footer_actions,
			ui.style(
				ui.button("Done", kit.dispatch({ kind = "pair_flow_done" }), "done"),
				{ variant = "primary", accessible_name = "Done" }
			)
		)
	else
		heading = "Computer unreachable"
		if native then
			table.insert(body_items, native)
		else
			table.insert(
				body_items,
				ui.style(
					ui.stack({
						ui.style(
							ui.text("Check that heiko is running on your computer and try again."),
							{ text = "body", mark = "failed" }
						),
					}),
					{ surface = "card", spacing = "small" }
				)
			)
		end
		table.insert(
			footer_actions,
			ui.style(
				ui.button("Enter address", kit.dispatch({ kind = "pair_flow_address" }), "address"),
				{ variant = "secondary", accessible_name = "Enter address" }
			)
		)
	end

	local header_row_items: { heiko.Piece } = {}
	if data.can_back then
		table.insert(
			header_row_items,
			ui.style(
				ui.button("Back", kit.dispatch({ kind = "pair_flow_back" }), "back"),
				{ variant = "ghost", icon = "back", accessible_name = "Back" }
			)
		)
	end
	table.insert(header_row_items, ui.style(ui.text(heading), { text = "heading", grow = true }))
	if data.can_cancel then
		table.insert(
			header_row_items,
			ui.style(
				ui.button("Cancel", kit.dispatch({ kind = "pair_flow_cancel" }), "cancel"),
				{ variant = "ghost", accessible_name = "Cancel" }
			)
		)
	end

	local header = ui.style(ui.row(header_row_items), { spacing = "small", align = "center" })
	local body = ui.style(ui.stack(body_items), { spacing = "normal" })

	if #footer_actions > 0 then
		local footer = ui.style(ui.row(footer_actions), { spacing = "small", align = "center" })
		return ui.with_header(header, ui.with_footer(body, footer))
	end
	return ui.with_header(header, body)
end

return table.freeze({ render = render })
