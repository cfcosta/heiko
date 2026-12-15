export type OutputsSaveConnection = "connected" | "offline" | "denied"
export type OutputsSaveRowStatus =
    | { read kind: "idle" }
    | { read kind: "saving", read operation_id: string }
    | { read kind: "saved", read label: string, read host_label: string, read version: number }
    | { read kind: "needs_review", read operation_id: string, read message: string }
    | { read kind: "failed", read message: string }
export type OutputsSaveRowState = {
    read key: string,
    read run: string,
    read path: string,
    read version: number,
    read status: OutputsSaveRowStatus,
    read can_save: boolean,
}
export type OutputsPendingSaveConfirm = {
    read operation_id: string,
    read host_id: string,
    read host_label: string,
    read row_key: string,
    read run: string,
    read path: string,
    read version: number,
    read destination_label: string,
}
export type OutputsDestination = {
    read project: string,
    read revision: string,
    read host_id: string,
    read host_label: string,
    read destination_label: string,
    read connection: OutputsSaveConnection,
    read rows: { read [number]: OutputsSaveRowState },
    read pending_confirm: OutputsPendingSaveConfirm?,
}
export type OutputsDestinationAction =
    | {
        read kind: "confirm_save",
        read operation_id: string,
        read host_id: string,
        read key: string,
        read version: number,
        read revision: string,
    }
    | {
        read kind: "request_save",
        read key: string,
        read run: string,
        read path: string,
        read version: number,
        read host_id: string,
        read revision: string,
    }
    | {
        read kind: "cancel_confirm",
        read key: string,
        read version: number,
        read revision: string,
    }
    | {
        read kind: "retry_save",
        read key: string,
        read run: string,
        read path: string,
        read version: number,
        read host_id: string,
        read revision: string,
    }
