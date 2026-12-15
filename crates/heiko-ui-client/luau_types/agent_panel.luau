export type AgentPanelStatus = "working" | "waiting" | "paused" | "at_cap" | "broken"
export type AgentVersionState = "live" | "failed" | "earlier"
export type AgentVersionRow = {
    read commit_short: string,
    read summary: string,
    read state: AgentVersionState,
    read passed_tests: number,
    read total_tests: number,
}
export type AgentEventRow = {
    read kind: string,
    read trigger: string,
    read id: string,
    read data_preview: string,
    read time: string,
}
export type AgentEventCard = {
    read count: number,
    read span: string,
    read events: { AgentEventRow },
}
export type AgentPanel = {
    read revision: string,
    read run_id: string,
    read agent: string,
    read status: AgentPanelStatus,
    read status_label: string,
    read model: string,
    read effort: string,
    read queued: number,
    read waits: number,
    read allowance_percent: string,
    read allowance_lit: number,
    read allowance_total: number,
    read can_pause: boolean,
    read can_resume: boolean,
    read can_allow_more: boolean,
    read can_open_details: boolean,
    read versions: { AgentVersionRow },
    read latest_events: { AgentEventCard },
    read sandbox_warning: string?,
    read broken_error: string?,
    read has_wakes_slot: boolean,
    read has_keys_slot: boolean,
}
export type AgentPanelAction =
    | { read kind: "pause", read agent: string }
    | { read kind: "resume", read agent: string }
    | { read kind: "allow_more", read agent: string }
    | { read kind: "open_details" }
