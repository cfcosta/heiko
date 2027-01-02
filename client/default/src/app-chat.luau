--!strict
-- The chat of an app, beside it. heiko draws what was said and the box to
-- write in.
local heiko = require("@heiko")
local kit = require("./ui-kit")
local tabs = require("./tabs")
local ui = heiko.ui

export type View = {
	title: string,
	token: string,
	error: string?,
	-- Nobody has written yet.
	empty: boolean,
	-- The MCP servers the app wants to use, and those it may use.
	asks: { string }?,
	servers: { string }?,
}

local CHAT = 392

-- The room the chat takes from the app.
local function width(window: heiko.Window): number
	return if tabs.size(window) == "both" then CHAT else 0
end

local function server(view: View, name: string, allow: boolean): heiko.Action
	return { kind = "app_chat", token = view.token, action = { op = "server", server = name, allow = allow } }
end

-- An app uses a server only after the person says so.
local function asks(view: View): { heiko.Piece }
	local cards: { heiko.Piece } = {}
	for _, name in view.asks or {} do
		table.insert(cards, kit.card({
			kit.body(view.title .. " wants to use " .. name .. ". Anyone who works on this app can then reach it through the app."),
			kit.row({
				kit.button("Allow " .. name, server(view, name, true), "app-allow-" .. name, "primary"),
				kit.button("Not now", server(view, name, false), "app-deny-" .. name, "ghost"),
			}, "small"),
		}, "normal"))
	end
	return cards
end

local function allowed(view: View): { heiko.Piece }
	local rows: { heiko.Piece } = {}
	for _, name in view.servers or {} do
		table.insert(rows, kit.between({
			kit.caption("This app may use " .. name .. "."),
			kit.button("Stop allowing " .. name, server(view, name, false), "app-revoke-" .. name, "ghost"),
		}, "small", "center"))
	end
	return rows
end

local function panel(view: View, window: heiko.Window, children: heiko.RootChildren, alone: boolean): heiko.Piece
	local measure = if alone then 760 else nil
	local said: { heiko.Piece } = {}
	local drawn = children["native/app-chat-body"]
	if drawn then table.insert(said, drawn) end
	if view.empty then
		table.insert(said, kit.caption("Ask for a change to " .. view.title .. ", or about what is in it. Write @ and a name to choose who answers."))
	end
	local body: heiko.Piece = ui.style(
		{ piece = "stack", key = "app-chat-" .. view.token, children = said },
		{ spacing = "normal", stick_bottom = true, max_width = measure }
	)
	local foot: { heiko.Piece } = if alone then asks(view) else {}
	local failed = kit.error_banner(view.error)
	if failed then table.insert(foot, failed) end
	table.insert(foot, assert(children["native/app-message"]))
	local footer = ui.style(kit.stack(foot, "small"), { max_width = measure })
	-- A phone has the name and the sizes in its own bar.
	if window.state.phone_navigation == nil then
		local sizes = tabs.sizes(window)
		local title = kit.heading("Chat")
		body = ui.with_header(if sizes then kit.between({ title, sizes }, "small", "center") else title, body)
	end
	return ui.with_footer(body, footer)
end

local function wrap(view: View, content: heiko.Piece, window: heiko.Window, children: heiko.RootChildren): heiko.Piece
	local size = tabs.size(window)
	if size == "session" then return panel(view, window, children, true) end
	if size ~= "both" then
		-- An app on its own still has the box to ask for something.
		local message = children["native/app-message"]
		return if message then ui.with_footer(content, message) else content
	end
	return ui.split(panel(view, window, children, false), content, CHAT, "right")
end

return table.freeze({ wrap = wrap, width = width, asks = asks, allowed = allowed })
