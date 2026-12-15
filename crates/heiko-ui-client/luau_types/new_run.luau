export type NewRunLaunchStatus =
    | { read kind: "pending" }
    | { read kind: "failed", read reason: string }
export type NewRunLaunchRow = {
    read request: string,
    read project: string,
    read headline: string,
    read model: string,
    read status: NewRunLaunchStatus,
}
export type NewRunRecentRow = {
    read run: string,
    read title: string,
    read status_label: string,
}
export type NewRun = {
    read project: string,
    read revision: string,
    read headline: string,
    read has_composer_slot: boolean,
    read launches: { read [number]: NewRunLaunchRow },
    read recent_runs: { read [number]: NewRunRecentRow },
}
export type NewRunAction =
    | { read kind: "retry_launch", read request: string, read revision: string }
    | { read kind: "edit_launch", read request: string, read revision: string }
    | { read kind: "dismiss_launch", read request: string, read revision: string }
    | { read kind: "open_recent_run", read run: string, read revision: string }
