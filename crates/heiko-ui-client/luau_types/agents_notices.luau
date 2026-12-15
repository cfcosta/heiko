export type AgentsNoticeKind = "note" | "choices" | "free_text"
export type AgentsNoticesSurface = "overview" | "inbox" | "inspector"
export type AgentsNoticeRow = {
    read agent: string,
    read notice_id: string,
    read revision: string,
    read kind: AgentsNoticeKind,
    read text: string,
    read at_ms: number,
    read choices: { read [number]: string },
    read draft: string,
    read pending: boolean,
    read error: string?,
    read input_key: string,
}
export type AgentsNotices = {
    read revision: string,
    read surface: AgentsNoticesSurface,
    read waiting_count: number,
    read notices: { read [number]: AgentsNoticeRow },
}
export type AgentsNoticesAction =
    | { read kind: "set_draft", read agent: string, read notice_id: string, read text: string }
    | { read kind: "answer", read agent: string, read notice_id: string, read answer: string }
    | { read kind: "dismiss", read agent: string, read notice_id: string }
