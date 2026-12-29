--!strict
-- A conversation belongs to the agent, so switching its apps keeps the draft.
local heiko = require("@heiko")
local kit = require("./ui-kit")
local ui = heiko.ui

type Chat = {
    messages: { { from: "person" | "assistant", text: string } },
    running: boolean,
}
type Handoff = {
    title: string,
    incoming: boolean,
    peer: string,
    delivery: { kind: "waiting" } | { kind: "retrying" } | { kind: "assigned", issue: string, proposal: string? },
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
}

local function width(window: heiko.Window): number
    return if window.viewport.width >= 1120 then 324 else 0
end

local function handoff_list(view: View, orders: { Handoff }, window: heiko.Window): heiko.Piece
    local board = window.state.issues_board
    local issues: { [string]: any } = {}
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
            if delivery.proposal then
                table.insert(lines, kit.caption(owner .. " proposed a change", "good"))
                table.insert(lines, kit.body(delivery.proposal))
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

local function wrap(view: View, content: heiko.Piece, window: heiko.Window, children: heiko.RootChildren): heiko.Piece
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
    if size == 0 then
        local chat = kit.button("Chat with " .. view.name, open, "team-open-chat", "secondary")
        return ui.with_header(if handoffs then kit.between({ chat, handoffs }, "small", "center") else chat, content)
    end
    local header = kit.between({
        kit.heading("Chat with " .. view.name),
        kit.button("Full chat", open, "team-open-chat", "ghost"),
    }, "small", "center")
    if handoffs then header = kit.stack({ header, handoffs }, "small") end
    local lines: { heiko.Piece } = {}
    local recent = view.recent
    if recent and #recent.messages > 0 then
        for _, line in recent.messages do
            local person = line.from == "person"
            local message = {
                kit.caption(if person then "You" else view.name, if person then "neutral" else "info"),
                kit.body(line.text),
            }
            table.insert(lines, if person then kit.card(message, "small") else kit.stack(message, "small"))
        end
    else
        table.insert(lines, kit.body(view.purpose))
    end
    if recent and recent.running then
        table.insert(lines, kit.caption(view.name .. " is working…", "info"))
    end
    local composer: { heiko.Piece } = {}
    local banner = kit.error_banner(view.error)
    if banner then table.insert(composer, banner) end
    table.insert(composer, assert(children["native/team-message"]))
    table.insert(composer, ui.style(ui.button(
        if view.pending then "Sending…" else "Send",
        { kind = "agent_message", token = view.token },
        "team-send"
    ), { variant = "primary", disabled = view.pending == true }))
    local panel = ui.with_footer(ui.with_header(header, kit.stack(lines, "large")), kit.stack(composer, "small"))
    return ui.split(panel, content, size, "right")
end

return table.freeze({ wrap = wrap, width = width })
