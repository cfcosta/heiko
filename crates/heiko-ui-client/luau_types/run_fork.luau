
export type TurnCheckpoint = {
    read id: string,
    read turn: number,
    read can_fork: boolean,
    read label: string,
}
export type FailedForkBanner = {
    read request: string,
    read turn: number?,
    read error: string,
    read prompt: string,
    read can_edit: boolean,
}
export type RunFork = {
    read run: string,
    read revision: string,
    read status_label: string?,
    read pending_request: string?,
    read checkpoints: { read [number]: TurnCheckpoint },
    read failure: FailedForkBanner?,
}
export type RunForkAction =
    | { read kind: "fork_at", read item: string, read turn: number }
    | { read kind: "retry", read request: string }
    | { read kind: "edit_draft", read request: string }
    | { read kind: "dismiss", read request: string }
