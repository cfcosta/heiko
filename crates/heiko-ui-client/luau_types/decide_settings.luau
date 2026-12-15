export type DecidePlacement = "models" | "key_page"
export type DecideKeyStatus = "unconfigured" | "configured" | "unreadable"
export type DecideSettings = {
    read revision: string,
    read placement: DecidePlacement,
    read status: DecideKeyStatus,
    read summary: string,
    read stats_line: string?,
    read can_enter_key: boolean,
    read can_forget: boolean,
    read has_key_slot: boolean,
}
export type DecideSettingsAction =
    | { read kind: "open_key_page" }
    | { read kind: "request_entry" }
    | { read kind: "forget" }
