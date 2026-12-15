export type ToolOutputFamily = "command" | "read" | "listing" | "find" | "grep" | "artifact_read" | "unavailable"
export type ToolOutputTone = "neutral" | "good" | "warn" | "bad" | "info"
export type ToolOutputReceiptPart = {
    read text: string,
    read tone: ToolOutputTone,
}
export type ToolOutputLine = {
    read number: number?,
    read text: string,
    read bad: boolean,
    read quiet: boolean,
}
export type ToolOutputSearchMatch = {
    read path: string,
    read number: number,
    read text: string,
    read matched: boolean,
    read spans: { read [number]: { read [number]: number } },
}
export type ToolOutputCard = {
    read call_id: string,
    read tool: string,
    read subject: string,
    read owner: string,
    read family: ToolOutputFamily,
    read mark: string,
    read going: boolean,
    read process_id: number?,
    read receipt: { read [number]: ToolOutputReceiptPart },
    read failed: string?,
    read lines: { read [number]: ToolOutputLine },
    read matches: { read [number]: ToolOutputSearchMatch },
    read names: { read [number]: string },
    read foot: { read [number]: string },
    read clipped: boolean,
    read total_lines: number,
    read page: number,
    read expanded: boolean,
    read copy_allowed: boolean,
    read unavailable_reason: string?,
    read mark_slot: string?,
    read receipt_slot: string?,
}
export type ToolOutput = {
    read run: string,
    read revision: string,
    read cards: { read [number]: ToolOutputCard },
}
export type ToolOutputAction =
    | { read kind: "toggle_expand", read call_id: string }
    | { read kind: "set_page", read call_id: string, read page: number }
