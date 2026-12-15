local heiko = require("heiko")
local ui = heiko.ui

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render(pair: any, _nav: heiko.Navigation, children: heiko.RootChildren, window: heiko.Window?): heiko.Piece
	local state: any = if window then (window :: any).state else nil
	local data: any = if state and state.pair_flow then state.pair_flow else pair
	local step = data.step
	local heading: string
	local detail: string
	local actions: {heiko.Piece} = {}
	if step == "welcome" then
		heading = "Pair with your computer"
		detail = "Scan the QR code from heiko on your computer or enter its address to connect."
		table.insert(actions, ui.button("Scan QR code", dispatch({kind = "pair_flow_scan"}), "scan"))
		table.insert(actions, ui.button("Enter address", dispatch({kind = "pair_flow_address"}), "address"))
	elseif step == "scan" then
		heading = "Scan pairing code"
		detail = "Open Phones in heiko on your computer and point the camera at its pairing QR code."
		table.insert(actions, ui.button("Enter address instead", dispatch({kind = "pair_flow_address"}), "address"))
	elseif step == "address" then
		heading = "Enter computer address"
		detail = "Type your computer's address and pairing code to connect."
	elseif step == "paired" then
		heading = "Paired"
		detail = "Connected to your computer. Your runs and inbox will stay in sync."
		table.insert(actions, ui.button("Done", dispatch({kind = "pair_flow_done"}), "done"))
	else
		heading = "Computer unreachable"
		detail = "Check that heiko is running on your computer and try again."
		table.insert(actions, ui.button("Enter address", dispatch({kind = "pair_flow_address"}), "address"))
	end
	if data.can_cancel then
		table.insert(actions, ui.button("Cancel", dispatch({kind = "pair_flow_cancel"}), "cancel"))
	end
	if data.can_back then
		table.insert(actions, ui.button("Back", dispatch({kind = "pair_flow_back"}), "back"))
	end
	local header = ui.style(ui.stack({
		ui.style(ui.text(heading), {text = "heading"}),
		ui.text(detail),
	}), {spacing = "normal"})
	local native = if data.has_native_controls then children["native/pairing-controls"] else nil
	local outgoing = ui.style(ui.row(actions), {spacing = "normal"})
	if native then
		return ui.with_header(header, ui.with_footer(native, outgoing))
	end
	return ui.with_header(header, outgoing)
end

return table.freeze({render = render})
