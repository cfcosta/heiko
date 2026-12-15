export type IssuesBoardMode = "board" | "list"
export type IssuesBoardColumn = {
    read id: string,
    read title: string,
    read count: number,
    read selected: boolean,
}
export type IssuesBoardFilter = {
    read id: string,
    read label: string,
    read active: boolean,
}
export type IssuesBoardView = {
    read id: string,
    read label: string,
    read selected: boolean,
}
export type IssuesBoardItem = {
    read id: string,
    read revision: string,
    read title: string,
    read column: string,
    read column_title: string,
    read priority: string,
    read runs: number,
    read run_title: string?,
    read run_status: string?,
    read blocked_by: string?,
    read can_start_run: boolean,
}
export type IssuesBoard = {
    read revision: string,
    read controls_revision: string,
    read project: string,
    read mode: IssuesBoardMode,
    read has_book: boolean,
    read has_moves: boolean,
    read can_create_issue: boolean,
    read total_count: number,
    read filtered_count: number,
    read selected_column: string?,
    read columns: { read [number]: IssuesBoardColumn },
    read filters: { read [number]: IssuesBoardFilter },
    read views: { read [number]: IssuesBoardView },
    read issues: { read [number]: IssuesBoardItem },
}
export type IssuesBoardAction =
    | { read kind: "mode", read mode: IssuesBoardMode }
    | { read kind: "column", read column: string }
    | { read kind: "filter", read filter: string }
    | { read kind: "open_view", read view: string }
    | { read kind: "open_issue", read issue: string }
    | { read kind: "start_run", read id: string }
    | { read kind: "new_issue" }
