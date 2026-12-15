export type WorkspaceRailSurface = "empty_no_repos" | "conflicts" | "your_changes" | "combined_diff"
export type WorkspaceRailPrimaryAction = "resolve_conflicts" | "move_to_run" | "open_terminal"
export type WorkspaceRailRunStatus = "in_progress" | "in_review"
export type WorkspaceRailQueuedRoute = {
    read target_run: string,
    read commit_title: string,
    read file_count: number,
}
export type WorkspaceRailRunRow = {
    read id: string,
    read revision: string,
    read title: string,
    read status: WorkspaceRailRunStatus,
    read running: boolean,
    read excluded: boolean,
    read optimistic_pending: boolean,
    read touched_repos: { read [number]: string },
    read conflicted: boolean,
    read needs_rebase: boolean,
    read main_conflict_paths: { read [number]: string },
    read queued_route: WorkspaceRailQueuedRoute?,
}
export type WorkspaceRailOmittedFile = {
    read repo: string,
    read path: string,
    read size: number,
    read max_size: number,
}
export type WorkspaceRailRepoError = {
    read repo: string,
    read message: string,
}
export type WorkspaceRailOriginSync = {
    read up_to_date: boolean,
    read behind_commits: number,
}
export type WorkspaceRailMoveFeedback =
    | { read kind: "pending", read target_run: string, read target_title: string }
    | { read kind: "queued", read target_run: string, read target_title: string, read file_count: number }
    | { read kind: "applied", read target_run: string, read target_title: string }
    | { read kind: "failed", read target_run: string, read target_title: string, read message: string }
export type WorkspaceRailExtractOutcome =
    | { read kind: "pending" }
    | { read kind: "created", read run: string, read title: string, read file_count: number }
    | { read kind: "failed", read message: string }
export type WorkspaceRail = {
    read revision: string,
    read controls_revision: string,
    read picker_revision: string,
    read project: string,
    read snapshot_loaded: boolean,
    read surface: WorkspaceRailSurface,
    read primary_action: WorkspaceRailPrimaryAction?,
    read can_open_terminal: boolean,
    read can_open_editor: boolean,
    read resolving_with_agent: boolean,
    read terminal_picker_open: boolean,
    read has_dirty: boolean,
    read dirty_added: number,
    read dirty_removed: number,
    read user_commits_above_megamerge: number,
    read repo_names: { read [number]: string },
    read included_run_count: number,
    read runs: { read [number]: WorkspaceRailRunRow },
    read origin_sync: WorkspaceRailOriginSync,
    read last_notice: string?,
    read repo_errors: { read [number]: WorkspaceRailRepoError },
    read omitted_large_files: { read [number]: WorkspaceRailOmittedFile },
    read move_feedback: WorkspaceRailMoveFeedback?,
    read extract_outcome: WorkspaceRailExtractOutcome?,
    read has_surface: boolean,
}
export type WorkspaceRailAction =
    | { read kind: "toggle_exclude", read run: string }
    | { read kind: "open_run", read run: string }
    | { read kind: "rebase_run", read run: string }
    | { read kind: "cancel_queued_route" }
    | { read kind: "retry_refresh" }
    | { read kind: "update_from_main" }
    | { read kind: "resolve_with_agent" }
    | { read kind: "open_terminal" }
    | { read kind: "launch_terminal", read repo: string? }
    | { read kind: "close_terminal_picker" }
    | { read kind: "open_editor" }
    | { read kind: "add_repositories" }
