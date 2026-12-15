export type CodemodeSourceKind = "live" | "stored" | "malformed"
export type CodemodeNestedStatus = "running" | "ok" | "error" | "unknown"
export type CodemodeNestedCallRow = {
    read inner_id: string,
    read scoped_key: string,
    read name: string,
    read args_preview: string,
    read status: CodemodeNestedStatus,
    read ms: number?,
    read error: string?,
    read cost_label: string?,
    read usage_uncertain: boolean,
    read progress: string?,
    read marks: { read [number]: string },
    read expanded: boolean,
    read body_slot: string?,
}
export type CodemodeCallCard = {
    read call_id: string,
    read owner: string,
    read source_kind: CodemodeSourceKind,
    read subject: string,
    read receipt: { read [number]: string },
    read failed: string?,
    read elapsed_label: string?,
    read rows: { read [number]: CodemodeNestedCallRow },
    read complete: boolean,
    read calls_open: boolean,
    read code_open: boolean,
    read printed_open: boolean,
    read script_text: string?,
    read printed_lines: { read [number]: string },
    read store_summary: string?,
    read has_script: boolean,
    read has_printed: boolean,
}
export type CodemodeCard = {
    read run: string,
    read revision: string,
    read cards: { read [number]: CodemodeCallCard },
}
export type CodemodeCardAction =
    | { read kind: "toggle_calls", read call_id: string }
    | { read kind: "toggle_script", read call_id: string }
    | { read kind: "toggle_printed", read call_id: string }
    | { read kind: "toggle_nested", read call_id: string, read inner_id: string }
