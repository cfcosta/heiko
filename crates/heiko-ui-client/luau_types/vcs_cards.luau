export type VcsCardKind = "status" | "diff" | "show" | "log" | "commit" | "confirm" | "spawn" | "fallback"
export type VcsChangeKind = "added" | "modified" | "removed"
export type VcsTooLargeFile = {
    read path: string,
    read size: number,
    read max_size: number,
    read summary: string,
}
export type VcsFileRow = {
    read file_id: string,
    read path: string,
    read kind: VcsChangeKind,
    read added: number,
    read removed: number,
    read conflicted: boolean,
    read binary: boolean,
    read metadata: string?,
    read expanded: boolean,
    read diff_slot: string?,
    read empty_note: string?,
}
export type VcsChangeRow = {
    read change_id: string,
    read short_id: string,
    read commit_id: string,
    read first_line: string,
    read description: string,
    read working_copy: boolean,
    read conflict: boolean,
    read divergent: boolean,
    read empty: boolean,
    read bookmarks: { read [number]: string },
    read state: { read [number]: string },
    read selected: boolean,
}
export type VcsCard = {
    read call_id: string,
    read tool: string,
    read owner: string,
    read kind: VcsCardKind,
    read subject: string,
    read receipt: { read [number]: string },
    read warning: string?,
    read files: { read [number]: VcsFileRow },
    read more_files: number,
    read truncated: boolean,
    read too_large: { read [number]: VcsTooLargeFile },
    read changes: { read [number]: VcsChangeRow },
    read more_changes: boolean,
    read author: string?,
    read parents: { read [number]: string },
    read fallback_note: string?,
}
export type VcsCards = {
    read run: string,
    read revision: string,
    read cards: { read [number]: VcsCard },
}
export type VcsCardsAction =
    | { read kind: "toggle_file", read call_id: string, read file_id: string }
    | { read kind: "pick_change", read call_id: string, read change_id: string }
