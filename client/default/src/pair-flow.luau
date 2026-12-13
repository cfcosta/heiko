local heiko = require("heiko")
local ui = heiko.ui

local function render(pair: heiko.PairFlow, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local step = pair.step
	local heading: string
	local detail: string
	local actions: {heiko.Piece} = {}
	if step == "welcome" then
		heading = "Pair with your computer"
		detail = "Scan the QR code from heiko on your computer or enter its address to connect."
		table.insert(actions, ui.button("Scan QR code", nav.pair_flow({kind = "scan"}), "scan"))
		table.insert(actions, ui.button("Enter address", nav.pair_flow({kind = "address"}), "address"))
	elseif step == "scan" then
		heading = "Scan pairing code"
		detail = "Open Phones in heiko on your computer and point the camera at its pairing QR code."
		table.insert(actions, ui.button("Enter address instead", nav.pair_flow({kind = "address"}), "address"))
	elseif step == "address" then
		heading = "Enter computer address"
		detail = "Type your computer's address and pairing code to connect."
	elseif step == "paired" then
		heading = "Paired"
		detail = "Connected to your computer. Your runs and inbox will stay in sync."
		table.insert(actions, ui.button("Done", nav.pair_flow({kind = "done"}), "done"))
	else
		heading = "Computer unreachable"
		detail = "Check that heiko is running on your computer and try again."
		table.insert(actions, ui.button("Enter address", nav.pair_flow({kind = "address"}), "address"))
	end
	if pair.can_cancel then
		table.insert(actions, ui.button("Cancel", nav.pair_flow({kind = "cancel"}), "cancel"))
	end
	if pair.can_back then
		table.insert(actions, ui.button("Back", nav.pair_flow({kind = "back"}), "back"))
	end
	local header = ui.style(ui.stack({
		ui.style(ui.text(heading), {text = "heading"}),
		ui.text(detail),
	}), {spacing = "normal"})
	local native = if pair.has_native_controls then children["native/pairing-controls"] else nil
	local outgoing = ui.style(ui.row(actions), {spacing = "normal"})
	if native then
		return ui.with_header(header, ui.with_footer(native, outgoing))
	end
	return ui.with_header(header, outgoing)
end

return table.freeze({render = render})
