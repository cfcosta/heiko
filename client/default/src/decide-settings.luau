--!strict

local heiko = require("heiko")
local ui = heiko.ui

local function dispatch(payload: any): heiko.Action
	return payload :: any
end

local function status_badge(status: heiko.DecideKeyStatus): heiko.Piece
	if status == "configured" then
		return ui.badge("Key saved", false)
	end
	if status == "unconfigured" then
		return ui.badge("No key", false)
	end
	return ui.badge("Status unavailable", true)
end

local function render_card(decide: heiko.DecideSettings, _nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(ui.row({
			status_badge(decide.status),
			ui.style(ui.text("TypeSafe"), { text = "heading" }),
		}), { spacing = "normal" }),
		ui.style(ui.text(decide.summary), { text = "caption" }),
	}

	local stats_line = decide.stats_line
	if type(stats_line) == "string" and #stats_line > 0 then
		table.insert(items, ui.style(ui.text(stats_line), { text = "caption" }))
	end

	local actions: { heiko.Piece } = {}
	if decide.placement == "models" then
		table.insert(
			actions,
			ui.button("Open key page", dispatch({ kind = "decide_open_key_page" }), "decide-open-key-page")
		)
	end
	if decide.can_forget then
		table.insert(
			actions,
			ui.button("Remove", dispatch({ kind = "decide_forget" }), "decide-forget-key")
		)
	end
	if decide.status == "unconfigured" and decide.can_enter_key and not decide.has_key_slot then
		table.insert(
			actions,
			ui.button("Add TypeSafe key", dispatch({ kind = "decide_request_entry" }), "decide-request-key")
		)
	end
	if #actions > 0 then
		table.insert(items, ui.style(ui.row(actions), { spacing = "normal" }))
	end

	if decide.status == "unconfigured" and decide.can_enter_key and decide.has_key_slot then
		local slot = children["native/decide-key-entry"]
		if slot then
			table.insert(items, slot)
		end
	end

	return ui.style(ui.stack(items), { spacing = "normal" })
end

local function render(decide: heiko.DecideSettings, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local card = render_card(decide, nav, children)
	if decide.placement == "key_page" then
		return ui.with_header(ui.style(ui.text("TypeSafe key"), { text = "heading" }), card)
	end
	return card
end

return table.freeze({
	render = render,
	render_card = render_card,
})
