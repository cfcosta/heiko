--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

type Stats = { model: string, requests: number, input_tokens: number, latency_p50_ms: number, failed: number }
type Key = { status: "configured" | "provided", stats: Stats } | { status: "unconfigured" | "unreadable" }
type View = Key & {
	placement: "models" | "key_page",
	save: "ready" | "pending" | "failed",
	editable: boolean,
	has_key_slot: boolean,
}

local function status_badge(status: string): heiko.Piece?
	if status == "configured" then
		return nil
	elseif status == "provided" then
		return ui.badge("Host provided", false)
	elseif status == "unconfigured" then
		return ui.badge("No key", false)
	end
	return ui.badge("Status unavailable", true)
end

local function summary(status: string): string
	if status == "unreadable" then
		return "TypeSafe key status could not be read. Key changes are disabled until status recovers."
	elseif status == "unconfigured" then
		return "Optional. Connect TypeSafe for browser and Codemode decisions."
	end
	return "Helps browser tools and Codemode choose between options."
end

local function render_card(
	decide: View,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local head_items: { heiko.Piece } = { kit.heading("TypeSafe") }
	local badge = status_badge(decide.status)
	if badge then
		table.insert(head_items, badge)
	end
	local items: { heiko.Piece } = {
		kit.row(head_items, "normal"),
		kit.caption(summary(decide.status)),
	}

	if decide.save == "pending" then
		table.insert(items, kit.caption("Saving key…"))
	elseif decide.save == "failed" then
		table.insert(items, kit.caption("Could not save key. Please try again.", "warn"))
	end

	if decide.status == "configured" or decide.status == "provided" then
		local stats = decide.stats
		local line = string.format(
			"%s · %d requests · %d input tokens · p50 %d ms",
			stats.model,
			stats.requests,
			stats.input_tokens,
			stats.latency_p50_ms
		)
		if stats.failed > 0 then
			line ..= string.format(" · %d failed", stats.failed)
		end
		table.insert(items, kit.caption(line))
	end

	local actions: { heiko.Piece } = {}
	if decide.placement == "models" then
		table.insert(
			actions,
			ui.button("Open key page", kit.dispatch({ kind = "decide_open_key_page" }), "decide-open-key-page")
		)
	end
	if decide.editable and decide.status == "configured" then
		table.insert(actions, ui.button("Remove", kit.dispatch({ kind = "decide_forget" }), "decide-forget-key"))
	end
	if decide.status == "unconfigured" and decide.editable and not decide.has_key_slot then
		table.insert(
			actions,
			ui.button("Add TypeSafe key", kit.dispatch({ kind = "decide_request_entry" }), "decide-request-key")
		)
	end
	if #actions > 0 then
		table.insert(items, kit.row(actions, "normal"))
	end

	if decide.has_key_slot then
		local slot = children["native/decide-key-entry"]
		if slot then
			table.insert(items, slot)
		end
	end

	return kit.stack(items, "normal")
end

local function render(decide: View, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local card = render_card(decide, nav, children)
	if decide.placement == "key_page" then
		return ui.with_header(kit.heading("TypeSafe key"), card)
	end
	return card
end

return table.freeze({
	render = render,
	render_card = render_card,
})
