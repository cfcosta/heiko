--!strict
-- A conversation belongs to the agent, so switching its apps keeps the draft.
local heiko = require("@heiko")
local kit = require("./ui-kit")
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
}

local function width(window: heiko.Window): number
    return if window.viewport.width >= 1120 then 324 else 0
end

local function handoff_list(view: View, orders: { Handoff }, window: heiko.Window): heiko.Piece
    local tracker = require("./issues-board")
    local board: tracker.Board? = window.state.issues_board
    local issues: { [string]: tracker.Card } = {}
    if board and not window.state.issue_editor then
        for _, item in board.issues do
            issues[item.target.id] = item
        end
    end
    local cards: { heiko.Piece } = {}
    for _, order in orders do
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
                }), "team-issue-" .. delivery.issue, "secondary"))
            end
        end
        table.insert(cards, kit.card(lines, "small"))
    end
    local header = kit.between({
        kit.heading("Handoffs"),
        kit.button(if width(window) == 0 then "Back" else "Back to chat",
            { kind = "agent_hide_handoffs", token = view.token }, "team-back", "ghost"),
    }, "small", "center")
    return ui.with_header(header, kit.stack(cards, "normal"))
end

local function composer(view: View, children: heiko.RootChildren): heiko.Piece
    local items: { heiko.Piece } = {}
    local banner = kit.error_banner(view.error)
    if banner then table.insert(items, banner) end
    table.insert(items, assert(children["native/team-message"]))
    table.insert(items, ui.style(ui.button(
        if view.pending then "Sending…" else "Send",
        { kind = "agent_message", token = view.token },
        "team-send"
    ), { variant = "primary", disabled = view.pending == true }))
    return kit.stack(items, "small")
end

local function settings(view: View): heiko.Piece
    return kit.button("Agent settings", { kind = "agent_workspace_settings", token = view.token }, "team-settings", "ghost")
end

local function first_request(view: View, children: heiko.RootChildren): heiko.Piece
    local function example(label: string, kind: string): heiko.Piece
        return ui.style(ui.button(label, { kind = kind, token = view.token }, kind),
            { variant = "secondary", disabled = view.pending == true or not view.can_suggest })
    end
    local welcome = ui.stack({
        kit.stack({
            kit.caption("Private workspace", "info"),
            kit.title(view.name),
            kit.body(view.purpose),
        }, "small"),
        kit.card({
            kit.heading("What should " .. view.name .. " do first?"),
            kit.caption("Write a request or choose an example to edit."),
            kit.row({
                example("Build an app", "agent_suggest_app"),
                example("Set a routine", "agent_suggest_routine"),
            }, "small"),
            composer(view, children),
        }, "normal"),
        kit.stack({
            kit.caption("Apps appear in this workspace. You can track assigned work in Issues."),
            kit.row({
                kit.button("View issues", { kind = "phone_tab", tab = "issues" }, "team-issues", "ghost"),
                settings(view),
            }, "small"),
        }, "small"),
    })
    return ui.style(welcome, { spacing = "large", max_width = 640 })
end

-- An unread reply needs the preview pane. On phones even the list
-- fills the screen. Only build the links in the slot that can show them.
local function apps(window: heiko.Window, children: heiko.RootChildren, slot: "inline" | "picker"): heiko.Piece?
    local state = window.state
    local view: View? = state.agent_team
    local inbox = state.inbox_list
    if not view or not view.apps or not inbox or inbox.showing_done then return nil end
    local notices, env = state.agents and state.agents.notices, state.direnv_contributions
    local occupied = state.inbox_preview ~= nil or (window.viewport.width < 720 and (
        #inbox.rows > 0 or children["native/inbox-plugin-rows"] ~= nil
        or notices ~= nil or (env ~= nil and #env.inbox_pending > 0)
    ))
    if slot ~= (if occupied then "picker" else "inline") then return nil end
    local compact = occupied or window.viewport.width < 1280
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
    local inbox = window.state.inbox_list
    if view.first_request and inbox and inbox.waiting == 0 and inbox.done == 0 and not inbox.showing_done
        and not window.state.inbox_preview and not children["native/inbox-plugin-rows"] then
        return first_request(view, children)
    end
    local open = { kind = "agent_open_chat", token = view.token }
    local size = width(window)
    -- On small screens the list takes the page. Opening an issue must
    -- reveal its detail, and returning to the board restores the list.
    local orders = if size == 0 and window.state.issue_detail then nil else view.handoffs
    local handoffs: heiko.Piece? = nil
    if orders then
        if view.show_handoffs then
            local panel = handoff_list(view, orders, window)
            return if size == 0 then panel else ui.split(panel, content, size, "right")
        end
        handoffs = ui.style(ui.button("Handoffs", { kind = "agent_show_handoffs", token = view.token }, "team-handoffs"),
            { variant = "secondary", badge = tostring(#orders) })
    end
    local tools: { heiko.Piece } = {}
    if inbox then table.insert(tools, settings(view)) end
    local links = apps(window, children, "picker")
    if links then table.insert(tools, app_picker(view, links, overlays)) end
    if handoffs then table.insert(tools, handoffs) end
    if size == 0 then
        local chat = kit.button("Chat with " .. view.name, open, "team-open-chat", "secondary")
        table.insert(tools, 1, chat)
        local bar = if #tools == 1 then chat elseif #tools == 2 then kit.between(tools, "small", "center")
            else kit.stack(kit.chunk_rows(tools, 2), "small")
        return ui.with_header(bar, content)
    end
    local header = kit.between({
        kit.heading("Chat with " .. view.name),
        kit.button("Full chat", open, "team-open-chat", "ghost"),
    }, "small", "center")
    if #tools > 0 then
        local rows = kit.chunk_rows(tools, 2)
        table.insert(rows, 1, header)
        header = kit.stack(rows, "small")
    end
    local native_chat = children["native/team-chat-body"]
    local body: heiko.Piece
    if native_chat then
        body = ui.style(
            {
                piece = "stack",
                key = "team-chat-" .. view.token,
                children = { native_chat },
            },
            { spacing = "none", stick_bottom = true }
        )
    else
        local lines: { heiko.Piece } = {}
        local recent = view.recent
        if recent and #recent.messages > 0 then
            for _, line in recent.messages do
                local person = line.from == "person"
                local message = {
                    kit.caption(if person then "You" else view.name, if person then "neutral" else "info"),
                    if person then kit.body(line.text) else ui.prose(line.text),
                }
                table.insert(lines, if person then kit.card(message, "small") else kit.stack(message, "small"))
            end
        else
            table.insert(lines, kit.body(view.purpose))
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
            { spacing = "large", stick_bottom = true }
        )
    end
    local panel = ui.with_footer(ui.with_header(header, body), composer(view, children))
    return ui.split(panel, content, size, "right")
end

return table.freeze({ wrap = wrap, width = width, apps = apps })
