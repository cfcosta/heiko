export type WorkspaceDiffChangeKind = "added" | "modified" | "removed"
export type WorkspaceDiffFilterRun = {
    read id: string,
    read title: string,
}
export type WorkspaceDiffFileRow = {
    read repo: string,
    read path: string,
    read revision: string,
    read kind: WorkspaceDiffChangeKind,
    read added: number,
    read removed: number,
    read touched_by: { read [number]: string },
    read selected: boolean,
}
export type WorkspaceDiffState =
    | { read kind: "loading" }
    | { read kind: "loaded", read slot: string, read revision: string }
    | { read kind: "unavailable", read reason: string?, read retry_revision: string }
    | { read kind: "failed", read message: string, read retry_revision: string }
export type WorkspaceDiff = {
    read revision: string,
    read filters_revision: string,
    read project: string,
    read snapshot_loaded: boolean,
    read repo_names: { read [number]: string },
    read repo_filter: string?,
    read runs: { read [number]: WorkspaceDiffFilterRun },
    read run_filter: string?,
    read total_file_count: number,
    read has_repo_errors: boolean,
    read has_omitted_files: boolean,
    read files: { read [number]: WorkspaceDiffFileRow },
    read selected_state: WorkspaceDiffState?,
}
export type WorkspaceDiffAction =
    | { read kind: "set_repo_filter", read repo: string? }
    | { read kind: "set_run_filter", read run: string? }
    | { read kind: "clear_filters" }
    | { read kind: "select_file", read repo: string, read path: string }
    | { read kind: "retry_file_diff", read repo: string, read path: string }
