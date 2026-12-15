export type HistoryRow = {
    read id: string,
    read project: string,
    read title: string,
    read subtitle: string,
    read meta: string,
    read status: string,
    read selected: boolean,
}
export type History = {
    read revision: string,
    read project: string?,
    read count: number,
    read start: number,
    read anchor_index: number?,
    read selected_run: string?,
    read rows: { read [number]: HistoryRow },
}
export type HistoryAction = {
    read kind: "open",
    read run: string,
}
