export type AgentKeysPlacement = "inspector_preview" | "full_page"
export type AgentKeyEntryPhase = "offered" | "editing" | "retry" | "saved" | "rejected" | "cancelled"
export type AgentKeyActiveEntry = {
    read target: string,
    read phase: AgentKeyEntryPhase,
}
export type AgentSecretRow = {
    read agent: string,
    read name: string,
    read revision: string,
    read is_set: boolean,
    read pending: boolean,
}
export type AgentKeys = {
    read revision: string,
    read placement: AgentKeysPlacement,
    read agent: string,
    read project_id: string,
    read can_manage: boolean,
    read offline_reason: string?,
    read secrets: { read [number]: AgentSecretRow },
    read active_entry: AgentKeyActiveEntry?,
    read has_entry_slot: boolean,
}
export type AgentKeysAction =
    | { read kind: "open_full", read project_id: string }
    | { read kind: "back" }
    | { read kind: "begin_set", read agent: string, read name: string? }
    | { read kind: "cancel_entry" }
    | { read kind: "request_remove", read agent: string, read name: string }
