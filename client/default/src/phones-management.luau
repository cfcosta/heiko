--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function render_allow(
	view: heiko.PhonesManagement,
	nav: heiko.Navigation
): heiko.Piece
	local off_control: heiko.Piece
	local on_control: heiko.Piece
	if view.allowed then
		off_control = kit.button("Off", nav.phones_management({ kind = "set_allowed", allowed = false }), "phones-allow-off", "secondary")
		on_control = ui.style(ui.badge("On", false), { tone = "good" })
	else
		off_control = ui.style(ui.badge("Off", false), { tone = "neutral" })
		on_control = kit.button("On", nav.phones_management({ kind = "set_allowed", allowed = true }), "phones-allow-on", "secondary")
	end

	local items: { heiko.Piece } = {
		kit.between({ ui.text("Allow phones"), kit.row({ off_control, on_control }, "small") }, "small"),
		kit.caption("Only while this app is open, on your network or through your VPN.", "neutral"),
	}

	local err = kit.non_empty(view.error)
	if err then
		table.insert(items, ui.style(ui.text(err), { tone = "bad" }))
	end

	return kit.card(items, "small")
end

local function render_addresses(
	view: heiko.PhonesManagement,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local listening = kit.non_empty(view.listening)
	local rows: { heiko.Piece } = {
		kit.between({
			kit.caption("Listen on"),
			if listening then kit.caption(listening, "good") else kit.caption("Not listening", "neutral"),
		}, "small"),
	}
	for _, addr in view.addresses do
		local label_piece: heiko.Piece = if addr.active
			then ui.style(ui.badge(addr.label, false), { tone = "good" })
			else kit.button(addr.label, nav.phones_management({ kind = "listen_on", id = addr.id }), "phones-listen-" .. addr.id, "ghost")
		local ip_piece = kit.caption(addr.ip, "neutral")
		if compact then
			table.insert(rows, kit.stack({ label_piece, ip_piece }, "none"))
		else
			table.insert(rows, kit.between({ label_piece, ip_piece }, "small"))
		end
	end

	return kit.card(rows, "small")
end

local function render_paired(
	view: heiko.PhonesManagement,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local title = if #view.paired > 0
		then string.format("Paired phones (%d)", #view.paired)
		else "Paired phones"
	local items: { heiko.Piece } = { kit.caption(title) }

	if #view.paired == 0 then
		table.insert(items, ui.style(ui.text("No phones yet."), { tone = "neutral" }))
		return kit.card(items, "small")
	end

	for _, device in view.paired do
		local last_seen = kit.non_empty(device.last_seen)
		local seen = if last_seen then "last seen " .. last_seen else "never connected"
		local detail = string.format("Paired %s · %s", device.paired_at, seen)
		local name_piece = ui.text(device.name)
		local revoke_btn = kit.button("Revoke", nav.phones_management({ kind = "revoke", id = device.id }), "phones-revoke-" .. device.id, "ghost")
		local detail_piece = kit.caption(detail, "neutral")
		if compact then
			table.insert(items, kit.stack({ name_piece, detail_piece, revoke_btn }, "none"))
		else
			table.insert(items, kit.stack({ kit.between({ name_piece, revoke_btn }, "small"), detail_piece }, "none"))
		end
	end

	return kit.card(items, "small")
end

local function render(
	view: heiko.PhonesManagement,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 960
	local header = kit.between({ kit.heading("Phones") })

	local main_sections: { heiko.Piece } = { render_allow(view, nav) }
	if view.allowed then
		table.insert(main_sections, render_addresses(view, compact, nav))
	end
	table.insert(main_sections, render_paired(view, compact, nav))

	local main_col = kit.stack(main_sections, "normal")
	local pairing = if view.has_pairing_slot then children["native/phones-pairing"] else nil

	if pairing then
		local pairing_card = kit.card({ pairing })
		if compact then
			return ui.with_header(header, kit.stack({ main_col, pairing_card }, "normal"))
		end
		return ui.with_header(header, ui.split(main_col, pairing_card, 460))
	end

	return ui.with_header(header, main_col)
end

return table.freeze({ render = render })
