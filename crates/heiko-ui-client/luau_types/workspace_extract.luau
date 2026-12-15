export type WorkspaceExtractPhase = "idle" | "pending" | "created" | "failed"
export type WorkspaceExtractModelRef = {
    read model: string,
    read effort: string,
    read speed: string,
}
export type WorkspaceExtract = {
    read project: string,
    read snapshot_revision: number,
    read revision: string,
    read can_start: boolean,
    read phase: WorkspaceExtractPhase,
    read model: WorkspaceExtractModelRef?,
    read request_id: string?,
    read created_run: string?,
    read created_title: string?,
    read file_count: number,
    read error: string?,
}
export type WorkspaceExtractAction =
    | { read kind: "start", read project: string, read snapshot_revision: number }
    | { read kind: "open_created_run", read project: string, read run: string, read request_id: string? }
