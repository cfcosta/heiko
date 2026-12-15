export type ReviewOpenRepoSnapshot = {
    read repo: string,
    read head_revision: string?,
    read base: string,
    read title: string,
    read body: string,
}
export type ReviewOpenState = "unavailable" | "ready" | "opening" | "failed" | "opened"
export type ReviewOpen = {
    read run: string,
    read revision: string,
    read proposal_version: string,
    read state: ReviewOpenState,
    read can_open: boolean,
    read can_retry: boolean,
    read label: string,
    read repos: { read [number]: ReviewOpenRepoSnapshot },
    read error: string?,
    read outcome: string?,
}
export type ReviewOpenAction =
    | {
        read kind: "open",
        read run: string,
        read proposal_version: string,
        read repos: { read [number]: ReviewOpenRepoSnapshot },
        read confirmed: boolean,
    }
