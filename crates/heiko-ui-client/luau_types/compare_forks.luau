export type CompareBranchRole = "main" | "fork"
export type CompareFileChangeKind = "added" | "modified" | "removed"
export type CompareFileDiffSummary = {
    read path: string,
    read kind: CompareFileChangeKind,
    read added: number,
    read removed: number,
}
export type CompareBranchCard = {
    read role: CompareBranchRole,
    read run_id: string,
    read title: string,
    read status: string,
    read model: string,
    read turn_summary: string,
    read diff_summary: string,
}
export type CompareDiffState =
    | { read kind: "loading" }
    | { read kind: "ready", read between: { read [number]: CompareFileDiffSummary } }
    | { read kind: "unavailable", read reason: string }
    | { read kind: "idle" }
export type CompareConfirmDrop = {
    read main_id: string,
    read fork_id: string,
}
export type CompareForks = {
    read main_id: string,
    read fork_id: string,
    read revision: string,
    read main_card: CompareBranchCard,
    read fork_card: CompareBranchCard,
    read diff_state: CompareDiffState,
    read pending_confirm: CompareConfirmDrop?,
    read can_back: boolean,
}
export type CompareForksAction =
    | { read kind: "confirm_drop_fork", read main_id: string, read fork_id: string, read revision: string }
    | { read kind: "keep_main", read main_id: string, read fork_id: string, read revision: string }
    | { read kind: "keep_fork", read main_id: string, read fork_id: string, read revision: string }
    | { read kind: "request_drop_fork", read main_id: string, read fork_id: string, read revision: string }
    | { read kind: "cancel_drop", read main_id: string, read fork_id: string, read revision: string }
    | { read kind: "back", read main_id: string, read fork_id: string, read revision: string }
