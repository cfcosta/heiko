export type BeadsExportState =
    | { read kind: "unavailable", read reason: string }
    | { read kind: "partial_graph_only", read count: number }
    | {
        read kind: "ready",
        read jsonl: string,
        read issue_count: number,
        read truncated: boolean,
        read byte_len: number,
    }
export type BeadsImportPhase =
    | { read kind: "idle" }
    | { read kind: "confirming", read target_project: string, read line_count: number }
    | { read kind: "submitting" }
    | { read kind: "succeeded", read summary: string }
    | { read kind: "failed", read message: string }
export type BeadsPage = {
    read project: string,
    read project_label: string,
    read revision: string,
    read offline: boolean,
    read can_export: boolean,
    read can_import: boolean,
    read export: BeadsExportState,
    read import_phase: BeadsImportPhase,
    read import_input_slot: string,
}
export type BeadsPageAction =
    | { read kind: "refresh_export", read project: string, read revision: string }
    | { read kind: "request_import", read project: string, read revision: string }
    | { read kind: "confirm_import", read project: string, read revision: string }
    | { read kind: "cancel_import", read project: string, read revision: string }
