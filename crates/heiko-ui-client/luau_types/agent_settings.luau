export type AgentSettingsField = "model" | "effort" | "daily_cap" | "window_secs"
export type AgentSettingsChoice = {
    read id: string,
    read label: string,
    read value: string,
    read active: boolean,
}
export type AgentSettingsRow = {
    read field: AgentSettingsField,
    read label: string,
    read caption: string,
    read choices: { read [number]: AgentSettingsChoice },
}
export type AgentSettings = {
    read revision: string,
    read scope_project: string?,
    read rows: { read [number]: AgentSettingsRow },
    read error: string?,
}
export type AgentSettingsAction = {
    read kind: "select",
    read field: AgentSettingsField,
    read choice_id: string,
}
