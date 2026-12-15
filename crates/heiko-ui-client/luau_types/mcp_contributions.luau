export type McpStatusTone = "quiet" | "warn" | "danger"
export type McpHintTone = "neutral" | "good" | "bad"
export type McpHintStamp = {
    read label: string,
    read tone: McpHintTone,
}
export type McpBodyKind = "structured" | "text" | "partial" | "args" | "error"
export type McpKeyValue = {
    read key: string,
    read value: string,
}
export type McpSidebarEntry = {
    read project: string,
    read label: string,
    read target_page: string,
}
export type McpStatusLine = {
    read owner: string,
    read state: string,
    read tone: McpStatusTone,
}
export type McpPendingApproval = {
    read item_id: string,
    read project: string,
    read server: string,
    read repo: string,
    read transport: string,
    read entry_preview: string,
    read hash: string,
    read prompt: string,
}
export type McpToolCard = {
    read call_id: string,
    read server_id: string,
    read server: string,
    read tool: string,
    read subject: string,
    read hints: { McpHintStamp },
    read body_kind: McpBodyKind,
    read preview: string,
    read pairs: { McpKeyValue },
    read failed: string?,
    read truncated: boolean,
}
export type McpContributions = {
    read revision: string,
    read project: string?,
    read sidebar: McpSidebarEntry?,
    read status: McpStatusLine?,
    read inbox: { McpPendingApproval },
    read cards: { McpToolCard },
}
export type McpContributionsAction =
    | { read kind: "open_servers", read project: string }
    | { read kind: "approve_pending", read project: string, read server: string, read hash: string }
    | { read kind: "defer_pending", read project: string, read server: string, read hash: string }
    | { read kind: "reconnect_server", read project: string?, read server: string }
    | { read kind: "sign_in_server", read project: string?, read server: string }
