export type DirenvBannerState =
    | { read kind: "none" }
    | { read kind: "loading", read run_id: string, read since_ms: number }
    | {
        read kind: "failed",
        read run_id: string,
        read exit_code: string,
        read output_preview: string,
    }
export type DirenvPendingDecision = {
    read project_id: string,
    read repo: string,
    read run_id: string,
    read content_digest: string,
    read revision: string,
    read inbox_item_id: string,
}
export type DirenvMenuRepo = {
    read project_id: string,
    read repo: string,
    read enabled: boolean,
    read revision: string,
}
export type DirenvContributions = {
    read revision: string,
    read banner: DirenvBannerState,
    read composer_pending: DirenvPendingDecision?,
    read inbox_pending: { read [number]: DirenvPendingDecision },
    read menu_project: string?,
    read direnv_installed: boolean,
    read menu_repos: { read [number]: DirenvMenuRepo },
    read has_review_slot: boolean,
}
export type DirenvContributionsAction =
    | {
        read kind: "open_review",
        read project_id: string,
        read repo: string,
        read content_digest: string,
    }
    | { read kind: "reload", read run_id: string }
    | {
        read kind: "toggle_menu_repo",
        read project_id: string,
        read repo: string,
        read load: boolean,
    }
