export type McpEditorScope =
    | { read kind: "global" }
    | { read kind: "project", read project: string }
export type McpEditorMode =
    | { read kind: "add" }
    | { read kind: "edit", read name: string }
export type McpEditorSavePhase =
    | { read kind: "idle" }
    | { read kind: "confirming" }
    | { read kind: "saving", read request_id: string, read submitted_version: number }
    | { read kind: "rejected", read message: string }
    | { read kind: "saved" }
export type McpEditorValidationState =
    | { read kind: "unchecked" }
    | { read kind: "valid" }
    | { read kind: "invalid", read message: string }
export type McpEditor = {
    read window_id: string,
    read scope: McpEditorScope,
    read revision: string,
    read mode: McpEditorMode?,
    read draft_version: number,
    read dirty: boolean,
    read offline: boolean,
    read validation: McpEditorValidationState,
    read validation_error: string?,
    read phase: McpEditorSavePhase,
    read request_token: string?,
    read native_editor_slot: string?,
    read editable_servers: { read [number]: string },
}
export type McpEditorAction =
    | { read kind: "open_add", read scope: McpEditorScope, read revision: string }
    | { read kind: "open_edit", read scope: McpEditorScope, read name: string, read revision: string }
    | { read kind: "request_save", read scope: McpEditorScope, read draft_version: number, read revision: string }
    | { read kind: "confirm_save", read scope: McpEditorScope, read request_token: string, read draft_version: number, read revision: string }
    | { read kind: "retry_save", read scope: McpEditorScope, read draft_version: number, read revision: string }
    | { read kind: "cancel", read scope: McpEditorScope, read revision: string }
