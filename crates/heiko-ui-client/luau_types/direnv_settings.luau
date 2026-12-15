export type DirenvRepoSetting = {
    read project_id: string,
    read repo_id: string,
    read label: string,
    read enabled: boolean,
    read content_digest: string,
    read revision: string,
}
export type DirenvSettings = {
    read revision: string,
    read scope_project: string?,
    read direnv_available: boolean,
    read rows: { read [number]: DirenvRepoSetting },
    read has_review_slot: boolean,
}
export type DirenvSettingsAction =
    | {
        read kind: "toggle_repo",
        read project_id: string,
        read repo_id: string,
        read load: boolean,
        read content_digest: string,
    }
