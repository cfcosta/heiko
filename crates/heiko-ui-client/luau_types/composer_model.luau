export type ComposerModelOpenMenu = "none" | "model" | "effort" | "speed"
export type ComposerModelMenu = "model" | "effort" | "speed"
export type ComposerModelOption = {
    read id: string,
    read provider: string,
    read active: boolean,
}
export type ComposerEffortOption = {
    read id: string,
    read label: string,
    read active: boolean,
}
export type ComposerSpeedOption = {
    read id: string,
    read label: string,
    read detail: string,
    read active: boolean,
}
export type ComposerModelView = {
    read revision: string,
    read model_label: string,
    read effort_label: string,
    read speed_label: string?,
    read show_speed: boolean,
    read open: ComposerModelOpenMenu,
    read models: { read [number]: ComposerModelOption },
    read efforts: { read [number]: ComposerEffortOption },
    read speeds: { read [number]: ComposerSpeedOption },
}
export type ComposerModelAction =
    | { read kind: "toggle", read menu: ComposerModelMenu }
    | { read kind: "select_model", read id: string, read provider: string }
    | { read kind: "select_effort", read effort: string }
    | { read kind: "select_speed", read speed: string }
    | { read kind: "close" }
