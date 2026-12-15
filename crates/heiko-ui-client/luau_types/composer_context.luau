export type ComposerIssueOption = { read id: string, read title: string, read active: boolean }
export type ComposerMountSlot = { read mount: string, read owner: string }
export type ComposerHint = { read placeholder: string, read has_prompt: boolean }
export type ComposerAnswer = { read placeholder: string, read owner: string, read action: string }
export type ComposerContext = {
read revision: string,
read project: string?,
read show_issue_picker: boolean,
read issue_picker_open: boolean,
read selected_issue_label: string,
read issues: { read [number]: ComposerIssueOption },
read bands: { read [number]: ComposerMountSlot },
read replacement: ComposerMountSlot?,
read hint: ComposerHint?,
read answer: ComposerAnswer?,
}
export type ComposerContextAction =
| { read kind: "toggle_issue_picker" }
| { read kind: "select_issue", read id: string? }
| { read kind: "apply_hint" }
