export type IssueDetailLaunchState = "idle" | "pending" | "failed"
export type IssueDetailRun = {
    read id: string,
    read title: string,
    read kind: string,
}
export type IssueDetailDep = {
    read id: string,
    read title: string,
}
export type IssueDetailPr = {
    read repo: string,
    read number: number,
    read state: string,
}
export type IssueDetail = {
    read revision: string,
    read project: string,
    read issue: string,
    read found: boolean,
    read title: string,
    read description: string,
    read column: string,
    read priority: string,
    read show_priority_pill: boolean,
    read tags: { read [number]: string },
    read runs: { read [number]: IssueDetailRun },
    read waits_on: { read [number]: IssueDetailDep },
    read blocks: { read [number]: IssueDetailDep },
    read prs: { read [number]: IssueDetailPr },
    read launch_state: IssueDetailLaunchState,
    read launch_error: string?,
    read can_launch: boolean,
    read can_edit: boolean,
    read has_triage: boolean,
    read has_moves: boolean,
}
export type IssueDetailAction =
    | { read kind: "back" }
    | { read kind: "start_run", read project: string, read issue: string }
    | { read kind: "open_dep", read project: string, read issue: string }
    | { read kind: "open_run", read run: string }
    | { read kind: "open_edit", read project: string, read issue: string }
