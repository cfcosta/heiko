--!strict
-- A conversation belongs to the agent, so switching its apps keeps the draft.
local heiko = require("@heiko")
local kit = require("./ui-kit")
local tabs = require("./tabs")
local ui = heiko.ui

type Chat = {
    messages: { { from: "person" | "assistant", text: string } },
    running: boolean,
}
type Tab = { title: string, token: string }
type App = { title: string, tabs: { Tab } }
type Answer = { kind: "proposal" | "reply", summary: string }
type Handoff = {
    title: string,
    incoming: boolean,
    peer: string,
    delivery: { kind: "waiting" } | { kind: "retrying" } | { kind: "assigned", issue: string, answer: Answer? },
}
type View = {
    token: string,
    name: string,
    purpose: string,
    recent: Chat?,
    pending: boolean?,
    error: string?,
    handoffs: { Handoff }?,
    show_handoffs: boolean?,
    first_request: boolean?,
    can_suggest: boolean?,
    apps: { App }?,
    -- The session of the change to an app on show.
    proposer: { run: string, name: string }?,
}

local CHAT = 392

local function width(window: heiko.Window): number
    return if window.viewport.width >= 1120 then CHAT else 0
end

local function handoff_list(view: View, orders: { Handoff }, window: heiko.Window): heiko.Piece
    local tracker = require("./issues-board")
    local board: tracker.Board? = window.state.issues_board
    local issues: { [string]: tracker.Card } = {}
    if board and board.issues and not window.state.issue_editor then
        for _, item in board.issues do
            issues[item.target.id] = item
        end
    end
    local cards: { heiko.Piece } = {}
    for index, order in orders do
        local delivery = order.delivery
        local owner = if order.incoming then view.name else order.peer
        local sender = if order.incoming then order.peer else view.name
        local lines = {
            kit.caption(sender .. " → " .. owner, "info"),
            kit.heading(order.title),
        }
        if delivery.kind == "waiting" then
            table.insert(lines, kit.caption("Waiting to send"))
        elseif delivery.kind == "retrying" then
            table.insert(lines, kit.caption("Delivery delayed. Heiko will try again.", "warn"))
        else
            -- Issue IDs are local. Only link through the recipient's own board.
            local item = if order.incoming then issues[delivery.issue] else nil
            if item then
                table.insert(lines, kit.caption(item.column_title))
            else
                table.insert(lines, kit.caption(owner .. "’s issues · " .. delivery.issue))
            end
            local answer = delivery.answer
            if answer then
                local action = if answer.kind == "proposal" then " proposed a change" else " replied"
                table.insert(lines, kit.caption(owner .. action, "good"))
                table.insert(lines, kit.body(answer.summary))
            end
            if item then
                table.insert(lines, kit.button("Open " .. delivery.issue, kit.dispatch({
                    kind = "issues_board_open_issue", target = item.target,
                }), "team-issue-" .. index .. "-" .. delivery.issue, "secondary"))
            end
        end
        table.insert(cards, kit.card(lines, "small"))
    end
    local header = kit.between({
        kit.heading("Handoffs"),
        kit.button(if width(window) == 0 and not tabs.size(window) then "Back" else "Back to chat",
            { kind = "agent_hide_handoffs", token = view.token }, "team-back", "ghost"),
    }, "small", "center")
    return ui.with_header(header, kit.stack(cards, "normal"))
end

local function composer(view: View, children: heiko.RootChildren): heiko.Piece
    local items: { heiko.Piece } = {}
    local banner = kit.error_banner(view.error)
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

local function apps(window: heiko.Window, _children: heiko.RootChildren, slot: "inline" | "picker"): heiko.Piece?
    local state = window.state
    local view: View? = state.agent_team
    local route: { route: string }? = state.route
    if not view or not view.apps or route == nil or route.route ~= "home" or slot ~= "inline" then return nil end
    local compact = window.viewport.width < 1280
    local cards = { kit.heading(view.name .. "’s apps") }
    for _, app in view.apps do
        local function link(tab: Tab, first: boolean): heiko.Piece
            local name = "Open " .. app.title
            if #app.tabs > 1 then name ..= " · " .. tab.title end
            return ui.style(ui.button(
                if first then name else tab.title,
                { kind = "agent_open_tab", token = tab.token },
                "team-tab-" .. tab.token
            ), {
                variant = if first then "secondary" else "ghost",
                accessible_name = name,
            })
        end
        local items = { link(app.tabs[1], true) }
        local tabs: { heiko.Piece } = {}
        for index, tab in app.tabs do
            if index > 1 then table.insert(tabs, link(tab, false)) end
        end
        for _, row in kit.chunk_rows(tabs, if compact then 2 else 3, "small") do
            table.insert(items, row)
        end
        table.insert(cards, kit.card(items, "small"))
    end
    return ui.style(ui.stack(cards), { max_width = 560, spacing = "normal" })
end

local function app_picker(view: View, links: heiko.Piece, overlays: { heiko.Overlay }): heiko.Piece
    if view.apps and #view.apps == 1 and #view.apps[1].tabs > 0 then
        return kit.button(
            "Apps",
            { kind = "agent_open_tab", token = view.apps[1].tabs[1].token },
            "team-apps-open",
            "secondary"
        )
    end
    local id = "team-apps"
    local close = kit.button("Close", kit.dispatch({ kind = "dismiss_overlay", id = id }), "team-apps-close", "ghost")
    table.insert(overlays, ui.overlay({
        id = id, anchor = "team-apps-open", kind = "sheet", label = view.name .. "’s apps",
        content = kit.stack({ close, links }, "small"),
    }))
    return kit.button("Apps", kit.dispatch({ kind = "open_overlay", id = id }), "team-apps-open", "secondary")
end

local function wrap(
    view: View, content: heiko.Piece, window: heiko.Window, children: heiko.RootChildren, overlays: { heiko.Overlay }
): heiko.Piece
    local is_home = window.state.route ~= nil and window.state.route.route == "home"
    local has_notices = window.state.agents ~= nil
        and window.state.agents.notices ~= nil
        and #window.state.agents.notices > 0
    if view.first_request and is_home and not has_notices then
        return first_request(view, children)
    end
    -- A tab says whether the chat shows. Other screens show it when there
    -- is room.
    local shown = tabs.size(window)
    if shown == "thing" then return content end
    local size = if shown then CHAT else width(window)
    local function beside(panel: heiko.Piece): heiko.Piece
        return if shown == "session" then panel else ui.split(panel, content, size, "right")
    end
    -- On small screens the list takes the page. Opening an issue must
    -- reveal its detail, and returning to the board restores the list.
    local orders = if size == 0 and window.state.issue_detail then nil else view.handoffs
    local handoffs: heiko.Piece? = nil
    if orders then
        if view.show_handoffs then
            local panel = handoff_list(view, orders, window)
            return if size == 0 then panel else beside(panel)
        end
        handoffs = ui.style(ui.button("Handoffs", { kind = "agent_show_handoffs", token = view.token }, "team-handoffs"),
            { variant = "ghost", badge = tostring(#orders) })
    end
    local tools: { heiko.Piece } = {}
    if is_home or window.state.issues_board or window.state.agent_app then
        table.insert(tools, settings(view))
    end
    local links = apps(window, children, "picker")
    if links then table.insert(tools, app_picker(view, links, overlays)) end
    if handoffs then table.insert(tools, handoffs) end
    if size == 0 then
        local open = { kind = "agent_open_chat", token = view.token }
        local chat = kit.button("Chat with " .. view.name, open, "team-open-chat", "secondary")
        table.insert(tools, 1, chat)
        local bar = if #tools == 1 then chat elseif #tools == 2 then kit.between(tools, "small", "center")
            else kit.stack(kit.chunk_rows(tools, 2), "small")
        return ui.with_header(bar, content)
    end
    local proposer = view.proposer
    local named = if proposer then proposer.name else view.name
    local name = ui.style(ui.text(named), { text = "heading", mark = "face:" .. named })
    if proposer then
        tools = { kit.button("Open session", { kind = "agent_open_proposer", token = view.token }, "team-open-proposer", "ghost") }
    end
    local sizes = tabs.sizes(window)
    if sizes then table.insert(tools, sizes) end
    local header = if #tools > 0 then kit.between({ name, kit.row(tools, "small", "center") }, "small", "center") else name
    local measure = if shown == "session" then 760 else nil
    local native_chat = children["native/team-chat-body"]
    local body: heiko.Piece
    if native_chat then
        body = ui.style(
            {
                piece = "stack",
                key = "team-chat-" .. view.token,
                children = { native_chat },
            },
            { spacing = "none", stick_bottom = true, max_width = measure }
        )
    else
        local lines: { heiko.Piece } = {}
        local recent = if proposer then nil else view.recent
        if recent and #recent.messages > 0 then
            for _, line in recent.messages do
                local person = line.from == "person"
                table.insert(lines, ui.style(
                    ui.stack({ if person then kit.body(line.text) else ui.prose(line.text) }),
                    { surface = if person then "message" else "said" }
                ))
            end
        else
            table.insert(lines, kit.body(if proposer then "This session is closed." else view.purpose))
        end
        if recent and recent.running then
            table.insert(lines, kit.caption(view.name .. " is working…", "info"))
        end
        body = ui.style(
            {
                piece = "stack",
                key = "team-chat-" .. view.token,
                children = lines,
            },
            { spacing = "none", stick_bottom = true, max_width = measure }
        )
    end
    -- A phone has the name, the settings and the halves in its own bar.
    local phone = window.state.phone_navigation ~= nil
    if proposer then return beside(ui.with_header(header, body)) end
    local message = composer(view, children)
    if measure then message = ui.style(ui.stack({ message }), { max_width = measure }) end
    local panel = ui.with_footer(if phone then body else ui.with_header(header, body), message)
    return beside(panel)
end

return table.freeze({ wrap = wrap, width = width, apps = apps })
