--!strict
-- The conversation with an agent: its page, and beside its other screens.
local heiko = require("@heiko")
local kit = require("./ui-kit")
local tabs = require("./tabs")
local ui = heiko.ui

type Chat = {
    messages: { { from: "person" | "assistant", text: string } },
    running: boolean,
}
type View = {
    token: string,
    name: string,
    purpose: string,
    recent: Chat?,
    pending: boolean?,
    error: string?,
    first_request: boolean?,
    can_suggest: boolean?,
    status: string?,
    status_label: string?,
    broken_error: string?,
    -- The session of the change to an app on show.
    proposer: { run: string, name: string }?,
}

local CHAT = 392

local function width(window: heiko.Window): number
    return if window.viewport.width >= 1120 then CHAT else 0
end

-- What stops the agent shows where the person is about to write.
local function stopped(view: View): string?
    if view.status == "broken" then return kit.non_empty(view.broken_error) or "This agent’s program is broken." end
    if view.status == "at_cap" then return view.name .. " reached its daily limit. It goes on tomorrow, or when you allow more." end
    return nil
end

local function composer(view: View, children: heiko.RootChildren): heiko.Piece
    local items: { heiko.Piece } = {}
    local banner = kit.error_banner(view.error or stopped(view))
    if banner then table.insert(items, banner) end
    table.insert(items, assert(children["native/team-message"]))
    return kit.stack(items, "small")
end

local function settings(view: View): heiko.Piece
    return ui.style(ui.button("", { kind = "agent_workspace_settings", token = view.token }, "team-settings"),
        { variant = "icon", icon = "settings", accessible_name = "Agent settings" })
end

local function first_request(view: View, children: heiko.RootChildren): heiko.Piece
    local function example(label: string, kind: string): heiko.Piece
        return ui.style(ui.button(label, { kind = kind, token = view.token }, kind),
            { variant = "secondary", disabled = view.pending == true or not view.can_suggest })
    end
    local welcome = ui.stack({
        kit.stack({
            kit.title(view.name),
            kit.body(view.purpose),
        }, "small"),
        kit.card({
            kit.heading("What should " .. view.name .. " do first?"),
            kit.row({
                example("Build an app", "agent_suggest_app"),
                example("Set a routine", "agent_suggest_routine"),
            }, "small"),
            composer(view, children),
        }, "normal"),
        kit.row({
            kit.button("View issues", { kind = "phone_tab", tab = "issues" }, "team-issues", "ghost"),
            settings(view),
        }, "small"),
    })
    return ui.style(welcome, { spacing = "large", max_width = 640 })
end

local function lines(view: View): { heiko.Piece }
    local proposer = view.proposer
    local recent = if proposer then nil else view.recent
    local said: { heiko.Piece } = {}
    for _, line in if recent then recent.messages else {} do
        local person = line.from == "person"
        table.insert(said, ui.style(
            ui.stack({ if person then kit.body(line.text) else ui.prose(line.text) }),
            { surface = if person then "message" else "said" }
        ))
    end
    if #said == 0 then
        table.insert(said, kit.body(if proposer then "This session is closed." else view.purpose))
    end
    if recent and recent.running then
        table.insert(said, kit.caption(view.name .. " is working…", "info"))
    end
    return said
end

-- The conversation with its header and the box to write in. `measure` keeps
-- it readable where it has the window for itself.
local function chat(
    view: View, window: heiko.Window, children: heiko.RootChildren, tools: { heiko.Piece }, measure: number?
): heiko.Piece
    local proposer = view.proposer
    local named = if proposer then proposer.name else view.name
    local name = ui.style(ui.text(named), { text = "heading", mark = "face:" .. named })
    local status = kit.non_empty(view.status_label)
    local title: heiko.Piece = if status and not proposer
        then kit.row({ name, ui.badge(status, view.status == "at_cap" or view.status == "broken") }, "small", "center")
        else name
    local header = if #tools > 0 then kit.between({ title, kit.row(tools, "small", "center") }, "small", "center") else title
    local native_chat = children["native/team-chat-body"]
    local body = ui.style(
        {
            piece = "stack",
            key = "team-chat-" .. view.token,
            children = if native_chat then { native_chat } else lines(view),
        },
        { spacing = "none", stick_bottom = true, max_width = measure }
    )
    if proposer then return ui.with_header(header, body) end
    local message = composer(view, children)
    if measure then message = ui.style(ui.stack({ message }), { max_width = measure }) end
    -- A phone has the name and the settings in its own bar.
    local phone = window.state.phone_navigation ~= nil
    return ui.with_footer(if phone then body else ui.with_header(header, body), message)
end

-- The page of an agent is the conversation with it.
local function home(view: View, window: heiko.Window, children: heiko.RootChildren): heiko.Piece
    if view.first_request then return first_request(view, children) end
    return chat(view, window, children, { settings(view) }, 760)
end

-- Another screen of the agent, with the conversation beside it.
local function wrap(
    view: View, content: heiko.Piece, window: heiko.Window, children: heiko.RootChildren
): heiko.Piece
    -- A tab says whether the chat shows. Other screens show it when there
    -- is room.
    local shown = tabs.size(window)
    if shown == "thing" then return content end
    local size = if shown then CHAT else width(window)
    local tools: { heiko.Piece } = {}
    if window.state.issues_board or window.state.agent_app then
        table.insert(tools, settings(view))
    end
    if size == 0 then
        local open = kit.dispatch({ kind = "navigate_route", route = { route = "home" } })
        table.insert(tools, 1, kit.button("Chat with " .. view.name, open, "team-open-chat", "secondary"))
        return ui.with_header(if #tools == 1 then tools[1] else kit.between(tools, "small", "center"), content)
    end
    if view.proposer then
        tools = { kit.button("Open session", { kind = "agent_open_proposer", token = view.token }, "team-open-proposer", "ghost") }
    end
    local sizes = tabs.sizes(window)
    if sizes then table.insert(tools, sizes) end
    local panel = chat(view, window, children, tools, if shown == "session" then 760 else nil)
    return if shown == "session" then panel else ui.split(panel, content, size, "right")
end

return table.freeze({ home = home, wrap = wrap, width = width })
