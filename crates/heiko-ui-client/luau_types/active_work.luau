export type ActiveWorkRow = {
    read run: string,
    read revision: string,
    read project: string,
    read title: string,
    read context: string,
    read tone: "neutral" | "good" | "warn" | "bad" | "info",
    read unread_label: string?,
    read live: boolean,
    read cancelling: boolean,
}
export type ActiveWorkLane = {
    read key: "needs_you" | "working" | "idle",
    read title: string,
    read count: number,
    read accent: boolean,
    read rows: { read [number]: ActiveWorkRow },
}
export type ActiveWork = {
    read revision: string,
    read title: string,
    read empty_message: string,
    read lanes: { read [number]: ActiveWorkLane },
}
export type ActiveWorkAction =
    | { read kind: "open", read run: string, read project: string }
    | { read kind: "stop", read run: string }
    | { read kind: "close", read run: string }
