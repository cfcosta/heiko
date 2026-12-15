export type ReviewStatusFreshness =
    | { read kind: "current" }
    | { read kind: "stale", read now_revision: string, read now_short: string }
    | { read kind: "unknown" }
export type ReviewStatusLink = {
    read label: string,
    read target: string,
}
export type ReviewStatusRepo = {
    read repo: string,
    read name: string,
    read head_branch: string,
    read base_branch: string,
    read state_label: string,
    read selected: boolean,
    read revision: string?,
    read pushed: string?,
    read head_revision: string?,
    read link: ReviewStatusLink?,
}
export type ReviewStatusValidation = {
    read repo: string,
    read kind: string,
    read outcome: string,
    read on_revision: string?,
    read on_short: string,
    read freshness: ReviewStatusFreshness,
    read vouches: boolean,
}
export type ReviewStatusCommit = {
    read title: string,
    read added: number,
    read removed: number,
}
export type ReviewStatus = {
    read run: string,
    read revision: string,
    read title: string,
    read summary: string?,
    read stage: string,
    read stage_key: string,
    read step: number,
    read steps: { read [number]: string },
    read review_label: string?,
    read error: string?,
    read blockers: { read [number]: string },
    read behind: { read [number]: string },
    read selected_repo: string?,
    read repos: { read [number]: ReviewStatusRepo },
    read validations: { read [number]: ReviewStatusValidation },
    read commits: { read [number]: ReviewStatusCommit },
    read has_native_controls: boolean,
    read diff_slot: string?,
}
export type ReviewStatusAction =
    | { read kind: "select_repo", read repo: string, read revision: string? }
    | { read kind: "open_link", read repo: string }
    | { read kind: "back_to_run" }
