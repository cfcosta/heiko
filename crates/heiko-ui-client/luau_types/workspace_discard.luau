export type WorkspaceDiscardPhase = "idle" | "confirming"
export type WorkspaceDiscardChangeKind = "added" | "modified" | "removed"
export type WorkspaceDiscardReviewedFile = {
    read repo: string,
    read path: string,
    read kind: WorkspaceDiscardChangeKind,
    read added: number,
    read removed: number,
}
export type WorkspaceDiscardRepoIdentity = {
    read repo: string,
    read megamerge_commit_id: string,
    read wc_commit_id: string,
    read user_commits_above_megamerge: number,
}
export type WorkspaceDiscard = {
    read project: string,
    read snapshot_revision: number,
    read revision: string,
    read phase: WorkspaceDiscardPhase,
    read can_offer: boolean,
    read prompt: string?,
    read notice: string?,
    read repos: { read [number]: WorkspaceDiscardRepoIdentity },
    read files: { read [number]: WorkspaceDiscardReviewedFile },
    read user_commits_above_megamerge: number,
}
export type WorkspaceDiscardAction =
    | { read kind: "offer", read project: string, read snapshot_revision: number }
    | { read kind: "confirm", read project: string, read snapshot_revision: number }
    | { read kind: "cancel", read project: string, read snapshot_revision: number }
