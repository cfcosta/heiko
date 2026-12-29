--!strict
-- A conversation belongs to the agent, so switching its apps keeps the draft.
local heiko = require("@heiko")
local kit = require("./ui-kit")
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
}

local function width(window: heiko.Window): number
    return if window.viewport.width >= 1120 then 324 else 0
end

local function wrap(view: View, content: heiko.Piece, window: heiko.Window, children: heiko.RootChildren): heiko.Piece
    local open = { kind = "agent_open_chat", token = view.token }
    local size = width(window)
    if size == 0 then
        return ui.with_header(kit.button("Chat with " .. view.name, open, "team-open-chat", "secondary"), content)
    end
    local header = kit.between({
        kit.heading("Chat with " .. view.name),
        kit.button("Full chat", open, "team-open-chat", "ghost"),
    }, "small", "center")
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
