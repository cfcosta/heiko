export type ComposerAttachmentSummary = {
    read id: string,
    read label: string,
    read size_label: string,
    read mime_type: string,
    read dimensions: { read [number]: number }?,
    read preview_mount: string?,
}
export type ComposerMediaView = {
    read revision: string,
    read draft_key: string,
    read supported: boolean,
    read attachments: { read [number]: ComposerAttachmentSummary },
}
export type ComposerMediaAction =
    | { read kind: "remove", read id: string }
    | { read kind: "preview", read id: string }
