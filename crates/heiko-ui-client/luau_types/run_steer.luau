export type PendingSteerStatus =
    | { read kind: "sending" }
    | { read kind: "queued" }
    | { read kind: "cancelled" }
    | { read kind: "failed", read error: string }
export type PendingSteerRow = {
    read id: number,
    read request: string,
    read text: string,
    read image_labels: { read [number]: string },
    read status: PendingSteerStatus,
    read recoverable: boolean,
}
export type EndedBar = {
    read headline: string,
    read parent_run: string?,
}
export type RunSteer = {
    read run: string,
    read project: string,
    read revision: string,
    read offline: boolean,
    read can_cancel: boolean,
    read cancelling: boolean,
    read pending: { read [number]: PendingSteerRow },
    read ended: EndedBar?,
}
export type RunSteerAction =
    | { read kind: "cancel_run", read run: string, read revision: string }
    | { read kind: "recover_steer", read run: string, read steer_id: number, read revision: string }
    | { read kind: "dismiss_steer", read run: string, read steer_id: number, read revision: string }
    | { read kind: "open_parent_run", read run: string, read revision: string }
    | { read kind: "start_new_run", read revision: string }
