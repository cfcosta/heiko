export type ComposerSubmitMode = "new_run" | "run" | "preview"
export type ComposerSubmitSaveState =
    | { read kind: "hidden" }
    | { read kind: "ready" }
    | { read kind: "saving", read request: string }
    | { read kind: "failed", read error: string, read can_restore: boolean }
export type ComposerSubmit = {
    read mode: ComposerSubmitMode,
    read project: string,
    read target_run: string?,
    read draft_key: string,
    read draft_version: string,
    read revision: string,
    read can_send: boolean,
    read send_label: string,
    read offline_blocked: boolean,
    read ime_or_menu_owns_enter: boolean,
    read attachment_count: number,
    read selected_issue: string?,
    read model_id: string,
    read save_state: ComposerSubmitSaveState,
}
export type ComposerSubmitAction =
    | {
        read kind: "send",
        read draft_key: string,
        read draft_version: string,
        read revision: string,
    }
    | {
        read kind: "save",
        read draft_key: string,
        read draft_version: string,
        read revision: string,
    }
    | {
        read kind: "retry_save",
        read draft_key: string,
        read draft_version: string,
        read revision: string,
    }
    | {
        read kind: "restore_saved_draft",
        read draft_key: string,
        read revision: string,
    }
    | {
        read kind: "dismiss_save",
        read draft_key: string,
        read revision: string,
    }
