export type ToolEditTool = "edit" | "write"
export type ToolArtifactKind = "text" | "image" | "binary" | "unavailable"
export type ToolArtifactEncoding = "utf8" | "base64"
export type ToolEditCard = {
    read call_id: string,
    read tool: ToolEditTool,
    read owner: string,
    read resource_id: string,
    read display_path: string,
    read root_label: string,
    read added: number,
    read removed: number,
    read created: boolean,
    read diff_slot: string?,
    read unavailable: string?,
    read can_open: boolean,
}
export type ToolArtifactRow = {
    read artifact_id: string,
    read revision: string,
    read title: string,
    read meta: string,
    read size_bytes: number,
    read short_digest: string,
    read kind: ToolArtifactKind,
    read preview_text: string?,
    read preview_offset: number,
    read next_offset: number?,
    read image_slot: string?,
    read error: string?,
    read selected: boolean,
    read can_open: boolean,
}
export type ToolArtifacts = {
    read run: string,
    read revision: string,
    read owner: string,
    read edits: { read [number]: ToolEditCard },
    read artifact_count: number,
    read artifacts: { read [number]: ToolArtifactRow },
    read grant_error: string?,
    read selected_artifact: string?,
}
export type ToolArtifactsAction =
    | { read kind: "select_artifact", read artifact_id: string }
    | {
        read kind: "preview_artifact",
        read artifact_id: string,
        read offset: number,
        read encoding: ToolArtifactEncoding,
    }
    | { read kind: "open_resource", read resource_id: string }
