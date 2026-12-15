export type VcsLandedState = "ready" | "empty" | "unavailable"
export type VcsLandedFileKind = "added" | "modified" | "removed"
export type VcsLandedChange = {
    read change_id: string,
    read short_id: string,
    read first_line: string,
    read is_tip: boolean,
    read conflict: boolean,
    read divergent: boolean,
    read empty: boolean,
    read bookmarks: { read [number]: string },
}
export type VcsLandedFile = {
    read file_key: string,
    read path: string,
    read kind: VcsLandedFileKind,
    read added: number,
    read removed: number,
    read conflicted: boolean,
    read binary: boolean,
    read expanded: boolean,
    read diff_slot: string?,
}
export type VcsLandedSummary = {
    read repo_id: string,
    read repo_name: string,
    read run_id: string,
    read landing_id: string,
    read landing_revision: string,
    read state: VcsLandedState,
    read unavailable_reason: string?,
    read change_count: number,
    read file_count: number,
    read changes: { read [number]: VcsLandedChange },
    read files: { read [number]: VcsLandedFile },
    read truncated: boolean,
}
export type VcsLanded = {
    read revision: string,
    read owner: string,
    read selected_landing: string?,
    read landings: { read [number]: VcsLandedSummary },
}
export type VcsLandedAction =
    | { read kind: "select_landing", read repo_id: string, read landing_id: string }
    | { read kind: "toggle_file", read repo_id: string, read landing_id: string, read path: string }
