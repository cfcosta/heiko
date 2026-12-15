
export type TranscriptRowKind =
    | { read kind: "pending", read index: number }
    | { read kind: "user", read text: string }
    | { read kind: "assistant", read text: string }
    | { read kind: "tool", read verb: string, read subject: string, read receipt: string, read status: string }
    | { read kind: "notice", read label: string, read detail: string?, read error: boolean }
    | { read kind: "turn_end", read turn: number, read can_fork: boolean, read fork_label: string }
    | { read kind: "pictures", read count: number }
    | { read kind: "anchor", read plugin: string, read key: string }
    | { read kind: "other", read label: string }
export type TranscriptRow = {
    read id: string,
    read revision: string,
    read selected: boolean,
    read item: TranscriptRowKind,
}
export type TranscriptPage = {
    read run: string,
    read revision: string,
    read count: number,
    read start: number,
    read anchor_index: number?,
    read follow_tail: boolean,
    read complete: boolean,
    read missing_count: number,
    read rows: { read [number]: TranscriptRow },
}
export type TranscriptPageAction =
    | { read kind: "select", read item: string }
    | { read kind: "fork", read item: string, read turn: number }
    | { read kind: "jump_to_latest" }
