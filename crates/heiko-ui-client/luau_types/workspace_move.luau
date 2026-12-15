export type WorkspaceMoveChangeKind = "added" | "modified" | "removed"
export type WorkspaceMoveModelRef = {
    read model: string,
    read effort: string,
    read speed: string,
}
export type WorkspaceMoveTargetRun = {
    read id: string,
    read title: string,
    read revision: string,
    read selected: boolean,
}
export type WorkspaceMoveDirtyFile = {
    read repo: string,
    read path: string,
    read revision: string,
    read kind: WorkspaceMoveChangeKind,
    read added: number,
    read removed: number,
    read selected: boolean,
    read can_open_editor: boolean,
}
export type WorkspaceMoveDependencyPrompt = {
    read revision: string,
    read blocking_runs: { read [number]: string },
    read first_run_id: string,
    read first_run_title: string,
    read paths: { read [number]: string },
    read selected_model: WorkspaceMoveModelRef,
}
export type WorkspaceMoveQueuedSlip = {
    read revision: string,
    read target_title: string,
    read file_count: number,
}
export type WorkspaceMove = {
    read revision: string,
    read controls_revision: string,
    read project: string,
    read multi_repo: boolean,
    read dirty_file_count: number,
    read dirty_repo_count: number,
    read dirty_added: number,
    read dirty_removed: number,
    read user_commits_above_megamerge: number,
    read target_runs: { read [number]: WorkspaceMoveTargetRun },
    read target_run: string?,
    read target_title: string?,
    read can_move_to_run: boolean,
    read can_start_new_run: boolean,
    read can_discard: boolean,
    read confirming_discard: boolean,
    read discard_prompt: string?,
    read move_pending_title: string?,
    read extract_pending: boolean,
    read dependency: WorkspaceMoveDependencyPrompt?,
    read queued_slip: WorkspaceMoveQueuedSlip?,
    read dirty_files: { read [number]: WorkspaceMoveDirtyFile },
}
export type WorkspaceMoveAction =
    | { read kind: "pick_target_run", read run: string }
    | { read kind: "move_to_run", read target_run: string }
    | { read kind: "start_new_run" }
    | { read kind: "choose_dependency_fork", read parent_run: string }
    | { read kind: "choose_dependency_move", read target_run: string }
    | { read kind: "dismiss_dependency" }
    | { read kind: "cancel_queued_route" }
    | { read kind: "click_discard" }
    | { read kind: "confirm_discard" }
    | { read kind: "cancel_discard" }
    | { read kind: "select_dirty_file", read repo: string, read path: string }
    | { read kind: "open_dirty_in_editor", read repo: string, read path: string }
