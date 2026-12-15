export type ReviewDraftWriteState =
    | { read kind: "unavailable" }
    | { read kind: "ready" }
    | { read kind: "writing" }
    | { read kind: "failed", read message: string }
export type ReviewDraftRepo = {
    read repo: string,
    read name: string,
    read head_branch: string,
    read base_branch: string,
    read draft_revision: string,
    read editable: boolean,
    read title_slot: string,
    read body_slot: string,
    read title: string,
    read body: string,
    read state_label: string?,
}
export type ReviewDraft = {
    read run: string,
    read revision: string,
    read draft_revision: string,
    read write_state: ReviewDraftWriteState,
    read can_write: boolean,
    read write_label: string,
    read error: string?,
    read repos: { read [number]: ReviewDraftRepo },
}
export type ReviewDraftAction =
    | { read kind: "write", read run: string, read revision: string, read draft_revision: string }
