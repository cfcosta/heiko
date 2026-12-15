export type ComposerSlashOwner = {
    read package: string,
    read plugin: string?,
}
export type ComposerSlashItem = {
    read name: string,
    read hint: string,
    read summary: string,
    read owner: ComposerSlashOwner,
    read popover_mount: string?,
}
export type ComposerSlashView = {
    read revision: string,
    read open: boolean,
    read active_index: number?,
    read items: { read [number]: ComposerSlashItem },
    read provider_popover_mount: string?,
}
export type ComposerSlashAction =
    | { read kind: "toggle" }
    | { read kind: "dismiss" }
    | { read kind: "select", read name: string }
