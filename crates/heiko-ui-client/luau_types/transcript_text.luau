
export type TranscriptTextLink = {
    read id: string,
    read url: string,
    read permitted: boolean,
}
export type TranscriptTextRowKind =
    | { read kind: "user", read text: string, read mount_slot: string? }
    | { read kind: "assistant", read preview: string, read rich_slot: string, read links: { read [number]: TranscriptTextLink } }
    | { read kind: "notice", read label: string, read detail: string?, read error: boolean, read retry: boolean }
    | { read kind: "anchor", read plugin: string, read key: string, read source_label: string, read mount_slot: string, read anchor_revision: string }
export type TranscriptTextRow = {
    read id: string,
    read revision: string,
    read kind: TranscriptTextRowKind,
}
export type TranscriptTextView = {
    read run: string,
    read revision: string,
    read rows: { read [number]: TranscriptTextRow },
    read context_slot: string?,
    read has_context: boolean,
}
export type TranscriptTextAction =
    | { read kind: "open_link", read item: string, read link_id: string, read url: string }
