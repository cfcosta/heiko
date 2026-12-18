--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")

local function dispatch(payload: { [string]: any }): heiko.Action
	return payload :: any
end

local function render_allow(view: any): heiko.Piece
	local off_control = ui.style(
		ui.button("Off", dispatch({ kind = "phones_set_allowed", allowed = false }), "phones-allow-off"),
		{ variant = "segment", selected = not view.allowed, accessible_name = "Off" }
	)
	local on_control = ui.style(
		ui.button("On", dispatch({ kind = "phones_set_allowed", allowed = true }), "phones-allow-on"),
		{ variant = "segment", selected = view.allowed, accessible_name = "On" }
	)
	local toggle = ui.style(ui.row({ off_control, on_control }), {
		surface = "segmented",
		spacing = "none",
		align = "center",
	})

	local items: { heiko.Piece } = {
		ui.style(
			ui.row({
				ui.style(ui.text("Allow phones"), { text = "heading" }),
				toggle,
			}),
			{ surface = "inset", justify = "between", align = "center", spacing = "normal" }
		),
		kit.caption("Only while this app is open, on your network or through your VPN.", "neutral"),
	}

	local err = kit.non_empty(view.error)
	if err then
		table.insert(items, ui.style(ui.text(err), { text = "caption", tone = "bad" }))
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

-- `grow` fills a row's width. In a compact stack it would fill the height
-- and leave the text no width, so the stacked pieces do not grow.
local function render_addresses(view: any, compact: boolean): heiko.Piece
	local listening = kit.non_empty(view.listening)
	local status_piece: heiko.Piece = if listening
		then ui.style(ui.text(listening), { text = "mono", mark = "done" })
		else kit.caption("Not listening", "neutral")

	local rows: { heiko.Piece } = {
		ui.style(
			ui.row({
				ui.style(ui.text("Listen on"), { text = "heading", grow = true }),
				status_piece,
			}),
			{ justify = "between", align = "center", spacing = "small" }
		),
	}
	for _, addr in view.addresses do
		local label_piece: heiko.Piece = if addr.active
			then ui.style(ui.text(addr.label), { text = "body", mark = "done", grow = not compact })
			else ui.style(
				ui.button(
					addr.label,
					dispatch({ kind = "phones_listen_on", id = addr.id }),
					"phones-listen-" .. addr.id
				),
				{ variant = "ghost", mark = "idle" }
			)
		local ip_piece = kit.mono(addr.ip)
		if compact then
			table.insert(rows, ui.style(ui.stack({ label_piece, ip_piece }), { surface = "inset", spacing = "none" }))
		else
			table.insert(
				rows,
				ui.style(
					ui.row({ label_piece, ip_piece }),
					{ surface = "inset", justify = "between", align = "center", spacing = "small" }
				)
			)
		end
	end

	return ui.style(ui.stack(rows), { spacing = "small" })
end

local function render_paired(view: any, compact: boolean): heiko.Piece
	local header_items: { heiko.Piece } = {
		ui.style(ui.text("Paired phones"), { text = "heading", grow = true }),
	}
	if #view.paired > 0 then
		table.insert(header_items, kit.mono(tostring(#view.paired)))
	end
	local items: { heiko.Piece } = {
		ui.style(ui.row(header_items), { justify = "between", align = "center", spacing = "small" }),
	}

	if #view.paired == 0 then
		table.insert(items, kit.caption("No phones yet.", "neutral"))
		return ui.style(ui.stack(items), { spacing = "small" })
	end

	for _, device in view.paired do
		local last_seen = kit.non_empty(device.last_seen)
		local seen = if last_seen then "last seen " .. last_seen else "never connected"
		local detail = string.format("Paired %s · %s", device.paired_at, seen)
		local name_piece = ui.style(ui.text(device.name), { text = "body", grow = not compact })
		local revoke_btn = ui.style(
			ui.button(
				"Revoke",
				dispatch({ kind = "phones_revoke", id = device.id, paired_at = device.paired_at }),
				"phones-revoke-" .. device.id
			),
			{ variant = "ghost" }
		)
		local detail_piece = kit.caption(detail, "neutral")
		if compact then
			table.insert(
				items,
				ui.style(ui.stack({ name_piece, detail_piece, revoke_btn }), { surface = "inset", spacing = "none" })
			)
		else
			table.insert(
				items,
				ui.style(
					ui.stack({
						ui.style(ui.row({ name_piece, revoke_btn }), { justify = "between", align = "center", spacing = "small" }),
						detail_piece,
					}),
					{ surface = "inset", spacing = "none" }
				)
			)
		end
	end

	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render(
	view: heiko.PhonesManagement,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local state: any = (window :: any).state
	local data: any = if state and state.phones_management then state.phones_management else view
	local compact = window.viewport.width < 960
	local header = kit.between({ kit.heading("Phones") })

	local main_sections: { heiko.Piece } = { render_allow(data) }
	if data.allowed then
		table.insert(main_sections, render_addresses(data, compact))
	end
	table.insert(main_sections, render_paired(data, compact))

	local main_col = ui.style(ui.stack(main_sections), { spacing = "large" })
	local pairing = if data.has_pairing_slot then children["native/phones-pairing"] else nil

	if pairing then
		if compact then
			return ui.with_header(header, ui.style(ui.stack({ main_col, pairing }), { spacing = "large" }))
		end
		return ui.with_header(header, ui.split(main_col, pairing, 460))
	end

	return ui.with_header(header, main_col)
end

return table.freeze({ render = render })
