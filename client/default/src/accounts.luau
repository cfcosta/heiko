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

local function setup(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece?
	return openrouter(window, nav, children, "setup")
		or google(window, nav, children, "setup")
		or chatgpt(window, nav, children, "setup")
end

local function models(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): { heiko.Piece }
	local cards: { heiko.Piece } = {}
	for _, draw in { chatgpt, openrouter, google } do
		local piece = draw(window, nav, children, "models")
		if piece then table.insert(cards, piece) end
	end
	local view = window.state.decide_settings
	if view and view.placement == "models" and kit.enabled(window, "heiko-decide") then
		table.insert(cards, require("./decide-settings").render_card(view, nav, children))
	end
	return cards
end

return table.freeze({ setup = setup, models = models })
