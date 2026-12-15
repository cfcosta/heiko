export type AgentWakesPlacement = "inspector_preview" | "full_page"
export type AgentWakeKind = "trigger" | "scheduled"
export type AgentWakeTriggerRow = {
    read name: string,
    read kind_label: string,
    read label: string,
    read connection: string?,
    read live: boolean?,
    read next_ms: number?,
    read last_ms: number?,
    read error: string?,
}
export type AgentWakeScheduledRow = {
    read agent: string,
    read name: string,
    read revision: string,
    read repeats: boolean,
    read next_ms: number,
    read note: string?,
    read pending: boolean,
}
export type AgentWakes = {
    read revision: string,
    read placement: AgentWakesPlacement,
    read agent: string,
    read project_id: string,
    read total_count: number,
    read preview_limit: number,
    read triggers: { read [number]: AgentWakeTriggerRow },
    read scheduled: { read [number]: AgentWakeScheduledRow },
    read confirming: string?,
    read can_open_full: boolean,
    read can_go_back: boolean,
}
export type AgentWakesAction =
    | { read kind: "open_full", read project_id: string }
    | { read kind: "back" }
    | { read kind: "request_unschedule", read agent: string, read name: string }
    | { read kind: "confirm_unschedule", read agent: string, read name: string }
    | { read kind: "cancel_confirm" }
