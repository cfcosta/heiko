--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function render_allow(
	view: heiko.PhonesManagement,
	nav: heiko.Navigation
): heiko.Piece
	local off_control: heiko.Piece
	local on_control: heiko.Piece
	if view.allowed then
		off_control = ui.style(
			ui.button(
				"Off",
				nav.phones_management({ kind = "set_allowed", allowed = false }),
				"phones-allow-off"
			),
			{ variant = "secondary" }
		)
		on_control = ui.style(ui.badge("On", false), { tone = "good" })
	else
		off_control = ui.style(ui.badge("Off", false), { tone = "neutral" })
		on_control = ui.style(
			ui.button(
				"On",
				nav.phones_management({ kind = "set_allowed", allowed = true }),
				"phones-allow-on"
			),
			{ variant = "secondary" }
		)
	end

	local toggle_group = ui.style(ui.row({ off_control, on_control }), { spacing = "small" })
	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				ui.text("Allow phones"),
				toggle_group,
			}),
			{ justify = "between", spacing = "small" }
		),
		ui.style(
			ui.text("Only while this app is open, on your network or through your VPN."),
			{ text = "caption", tone = "neutral" }
		),
	}

	if view.error and view.error ~= "" then
		table.insert(items, ui.style(ui.text(view.error), { tone = "bad" }))
	end

	return ui.style(ui.stack(items), { spacing = "small", surface = "card" })
end

local function render_addresses(
	view: heiko.PhonesManagement,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local heading_items: { heiko.Piece } = {
		ui.style(ui.text("Listen on"), { text = "caption" }),
	}
	if view.listening and view.listening ~= "" then
		table.insert(heading_items, ui.style(ui.text(view.listening), { text = "caption", tone = "good" }))
	else
		table.insert(heading_items, ui.style(ui.text("Not listening"), { text = "caption", tone = "neutral" }))
	end

	local rows: { heiko.Piece } = {
		ui.style(ui.row(heading_items), { justify = "between", spacing = "small" }),
	}
	for _, addr in view.addresses do
		local label_piece: heiko.Piece
		if addr.active then
			label_piece = ui.style(ui.badge(addr.label, false), { tone = "good" })
		else
			label_piece = ui.style(
				ui.button(
					addr.label,
					nav.phones_management({ kind = "listen_on", id = addr.id }),
					"phones-listen-" .. addr.id
				),
				{ variant = "ghost" }
			)
		end
		local ip_piece = ui.style(ui.text(addr.ip), { text = "caption", tone = "neutral" })
		if compact then
			table.insert(rows, ui.style(ui.stack({ label_piece, ip_piece }), { spacing = "none" }))
		else
			table.insert(rows, ui.style(ui.row({ label_piece, ip_piece }), { justify = "between", spacing = "small" }))
		end
	end

	return ui.style(ui.stack(rows), { spacing = "small", surface = "card" })
end

local function render_paired(
	view: heiko.PhonesManagement,
	compact: boolean,
	nav: heiko.Navigation
): heiko.Piece
	local title = if #view.paired > 0
		then string.format("Paired phones (%d)", #view.paired)
		else "Paired phones"
	local items: { heiko.Piece } = {
		ui.style(ui.text(title), { text = "caption" }),
	}

	if #view.paired == 0 then
		table.insert(items, ui.style(ui.text("No phones yet."), { tone = "neutral" }))
		return ui.style(ui.stack(items), { spacing = "small", surface = "card" })
	end

	for _, device in view.paired do
		local seen = if device.last_seen and device.last_seen ~= ""
			then "last seen " .. device.last_seen
			else "never connected"
		local detail = string.format("Paired %s · %s", device.paired_at, seen)
		local name_piece = ui.text(device.name)
		local revoke_btn = ui.style(
			ui.button(
				"Revoke",
				nav.phones_management({ kind = "revoke", id = device.id }),
				"phones-revoke-" .. device.id
			),
			{ variant = "ghost" }
		)
		local detail_piece = ui.style(ui.text(detail), { text = "caption", tone = "neutral" })
		if compact then
			table.insert(
				items,
				ui.style(ui.stack({ name_piece, detail_piece, revoke_btn }), { spacing = "none" })
			)
		else
			table.insert(
				items,
				ui.style(
					ui.stack({
						ui.style(ui.row({ name_piece, revoke_btn }), { justify = "between", spacing = "small" }),
						detail_piece,
					}),
					{ spacing = "none" }
				)
			)
		end
	end

	return ui.style(ui.stack(items), { spacing = "small", surface = "card" })
end

local function render(
	view: heiko.PhonesManagement,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 960
	local header = ui.style(
		ui.row({ ui.style(ui.text("Phones"), { text = "heading" }) }),
		{ justify = "between" }
	)

	local main_sections: { heiko.Piece } = {
		render_allow(view, nav),
	}
	if view.allowed then
		table.insert(main_sections, render_addresses(view, compact, nav))
	end
	table.insert(main_sections, render_paired(view, compact, nav))

	local main_col = ui.style(ui.stack(main_sections), { spacing = "normal" })
	local pairing = if view.has_pairing_slot then children["native/phones-pairing"] else nil

	if pairing then
		local pairing_card = ui.style(ui.stack({ pairing }), { surface = "card" })
		if compact then
			return ui.with_header(header, ui.style(ui.stack({ main_col, pairing_card }), { spacing = "normal" }))
		end
		return ui.with_header(header, ui.split(main_col, pairing_card, 460))
	end

	return ui.with_header(header, main_col)
end

return table.freeze({ render = render })
