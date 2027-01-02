--!strict

local heiko = require("@heiko")
local kit = require("./ui-kit")

type Placement = "models" | "setup"

local function chatgpt(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren, placement: Placement): heiko.Piece?
	local view = window.state.chatgpt_account
	if view and view.placement == placement and kit.enabled(window, "heiko-chatgpt") then
		return require("./chatgpt-account").render(view, window, nav, children)
	end
	return nil
end

local function openrouter(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren, placement: Placement): heiko.Piece?
	local view = window.state.openrouter_account
	if view and view.placement == placement and kit.enabled(window, "heiko-openrouter") then
		return require("./openrouter-account").render(view, window, nav, children)
	end
	return nil
end

local function google(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren, placement: Placement): heiko.Piece?
	local view = window.state.google_account
	if view and view.placement == placement and kit.enabled(window, "heiko-google") then
		return require("./google-account").render(view, window, nav, children)
	end
	return nil
end

export type SignIn = {
	name: string,
	detail: string,
	phase: string,
	action: heiko.Action,
	key: string,
	render: (heiko.Window, heiko.Navigation, heiko.RootChildren) -> heiko.Piece,
}

-- The sign-ins of the page that connects a model.
local function sign_ins(window: heiko.Window): { SignIn }
	local all: { SignIn } = {}
	local function add(draw: typeof(chatgpt), name: string, detail: string, phase: string, action: heiko.Action, key: string)
		table.insert(all, {
			name = name, detail = detail, phase = phase, action = action, key = key,
			render = function(w: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
				return draw(w, nav, children, "setup") or heiko.ui.text("")
			end,
		})
	end
	local gpt = window.state.chatgpt_account
	if gpt and gpt.placement == "setup" and kit.enabled(window, "heiko-chatgpt") then
		add(chatgpt, "ChatGPT", "Plus or Pro plan", gpt.phase, kit.dispatch({ kind = "chatgpt_sign_in", consent = false }), "chatgpt-sign-in")
	end
	local router = window.state.openrouter_account
	if router and router.placement == "setup" and kit.enabled(window, "heiko-openrouter") then
		add(openrouter, "OpenRouter", "Any model, paid per use", router.phase, kit.dispatch({ kind = "openrouter_sign_in" }), "openrouter-sign-in")
	end
	local ultra = window.state.google_account
	if ultra and ultra.placement == "setup" and kit.enabled(window, "heiko-google") then
		add(google, "Google AI Ultra", "Gemini models", ultra.phase, kit.dispatch({ kind = "google_sign_in", force_consent = false }), "google-sign-in")
	end
	return all
end

local function models(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): { heiko.Piece }
	local cards: { heiko.Piece } = {}
	for _, draw in { chatgpt, openrouter, google } do
		local piece = draw(window, nav, children, "models")
		if piece then table.insert(cards, piece) end
	end
	local keys = window.state.connect
	if keys and keys.placement == "models" then
		local piece = require("./key-providers").render(keys)
		if piece then table.insert(cards, piece) end
	end
	local view = window.state.decide_settings
	if view and view.placement == "models" and kit.enabled(window, "heiko-decide") then
		table.insert(cards, require("./decide-settings").render_card(view, nav, children))
	end
	return cards
end

return table.freeze({ sign_ins = sign_ins, models = models })
