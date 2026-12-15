export type ReviewMergeRepoRevision = {
    read repo: string,
    read head_revision: string?,
    read pr_revision: string?,
    read pushed_revision: string?,
    read checks_on: string?,
}
export type ReviewMergeState = "unavailable" | "ready" | "merging" | "failed" | "merged"
export type ReviewMerge = {
    read run: string,
    read revision: string,
    read state: ReviewMergeState,
    read can_merge: boolean,
    read can_retry: boolean,
    read label: string,
    read revisions: { read [number]: ReviewMergeRepoRevision },
    read error: string?,
    read outcome: string?,
}
export type ReviewMergeAction =
    | {
        read kind: "merge",
        read run: string,
        read revisions: { read [number]: ReviewMergeRepoRevision },
        read confirmed: boolean,
    }
