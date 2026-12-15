export type WorkspaceConflictResolutionState = "unresolved" | "ready_to_apply" | "markerless_needs_choice"
export type WorkspaceConflictManualChoice = "working_copy" | "keep_present" | "delete"
export type WorkspaceConflictModelRef = {
    read provider: string,
    read model: string,
}
export type WorkspaceConflictCollidingRun = {
    read id: string,
    read title: string,
    read revision: string,
}
export type WorkspaceConflictItem = {
    read repo: string,
    read path: string,
    read revision: string,
    read colliding_runs: { read [number]: string },
    read resolution_state: WorkspaceConflictResolutionState,
    read added: number,
    read removed: number,
    read diff_preview: string?,
    read can_open_editor: boolean,
}
export type WorkspaceConflicts = {
    read revision: string,
    read controls_revision: string,
    read project: string,
    read multi_repo: boolean,
    read resolving_with_agent: boolean,
    read selected_model: WorkspaceConflictModelRef,
    read colliding_runs: { read [number]: WorkspaceConflictCollidingRun },
    read conflicts: { read [number]: WorkspaceConflictItem },
    read local_error: string?,
}
export type WorkspaceConflictsAction =
    | { read kind: "exclude_run", read run: string }
    | { read kind: "apply_manual_resolution", read repo: string, read path: string, read choice: WorkspaceConflictManualChoice }
    | { read kind: "resolve_with_agent", read provider: string, read model: string }
    | { read kind: "open_in_editor", read repo: string, read path: string }
