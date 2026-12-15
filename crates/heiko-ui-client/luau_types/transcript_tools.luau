
export type FallbackSummary = {
    read args: string?,
    read output: string?,
    read output_is_error: boolean,
    read error: string?,
}
export type ToolStepRow = {
    read id: string,
    read call_id: string,
    read tool: string,
    read subject: string,
    read receipt: string,
    read mark: string,
    read loading: boolean,
    read has_body: boolean,
    read always_open: boolean,
    read expanded: boolean,
    read card_owner: string?,
    read mark_slot: string?,
    read receipt_slot: string?,
    read body_slot: string?,
    read action_slot: string?,
    read badge_slots: { read [number]: string },
    read card_body_slots: { read [number]: string },
    read stat_slots: { read [number]: string },
    read fallback: FallbackSummary?,
}
export type TranscriptTools = {
    read run: string,
    read revision: string,
    read rows: { read [number]: ToolStepRow },
}
export type TranscriptToolsAction =
    | { read kind: "toggle_expand", read call_id: string }
