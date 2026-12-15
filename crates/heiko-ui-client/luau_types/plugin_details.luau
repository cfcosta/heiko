export type PluginStandingKind = "active" | "waiting" | "failing" | "broken" | "disabled"
export type PluginTestRow = {
    read id: string,
    read file: string,
    read name: string,
    read passed: boolean,
    read error: string?,
    read expanded: boolean,
}
export type PluginPackageSummary = {
    read id: string,
    read revision: string,
    read name: string,
    read description: string,
    read version: string?,
    read standing: PluginStandingKind,
    read standing_label: string,
    read keeps_earlier: boolean,
    read overrides_built_in: boolean,
    read built_in: boolean,
    read passed_tests: number,
    read failed_tests: number,
    read total_tests: number,
    read grown: { string },
    read has_approval: boolean,
}
export type PluginDetailView = {
    read package: PluginPackageSummary?,
    read broken_error: string?,
    read steps_in: { string },
    read reaches: { string },
    read tests: { PluginTestRow },
    read has_settings_slot: boolean,
    read missing_entry: string?,
}
export type PluginDetails = {
    read revision: string,
    read repo_label: string,
    read overview_error: string?,
    read total: number,
    read active_count: number,
    read waiting_count: number,
    read failing_count: number,
    read disabled_count: number,
    read packages: { PluginPackageSummary },
    read detail: PluginDetailView?,
}
export type PluginDetailsAction =
    | { read kind: "approve", read id: string }
    | { read kind: "open_package", read id: string }
    | { read kind: "back_to_overview" }
    | { read kind: "toggle_test", read id: string }
    | { read kind: "set_enabled", read id: string, read enabled: boolean }
    | { read kind: "fork_built_in", read id: string }
    | { read kind: "revert_built_in", read id: string }
    | { read kind: "write_plugin" }
