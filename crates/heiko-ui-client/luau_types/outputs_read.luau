export type OutputsReadPhase = "loading" | "denied" | "ready" | "cached"
export type OutputsSortOrder = "newest_first" | "oldest_first" | "name_asc"
export type OutputsSavedStatus =
    | { read kind: "unsaved" }
    | { read kind: "saved", read label: string }
export type OutputsReadRow = {
    read key: string,
    read run: string,
    read path: string,
    read display_name: string,
    read safe_note: string?,
    read size_bytes: number,
    read version: number,
    read handed_at: number,
    read saved: OutputsSavedStatus,
}
export type OutputsRead = {
    read project: string,
    read revision: string,
    read phase: OutputsReadPhase,
    read stale: boolean,
    read page: number,
    read total: number,
    read has_more: boolean,
    read sort: OutputsSortOrder,
    read selected_key: string?,
    read items: { read [number]: OutputsReadRow },
}
export type OutputsReadAction =
    | { read kind: "select", read key: string, read revision: string }
    | { read kind: "open_run", read key: string, read run: string, read revision: string }
    | { read kind: "next_page", read revision: string }
    | { read kind: "prev_page", read revision: string }
