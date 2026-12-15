export type IssueTriageFeedbackTone = "info" | "good" | "bad"
export type IssueTriageFeedback = {
    read tone: IssueTriageFeedbackTone,
    read message: string,
}
export type IssueTriageMove = {
    read to: string,
    read label: string,
    read needs_reason: boolean,
    read revision: string,
}
export type IssueTriageProposal = {
    read id: string,
    read project: string,
    read issue: string,
    read base_column: string,
    read to: string,
    read title: string,
    read line: string,
    read confirm_label: string,
    read refuse_label: string,
    read revision: string,
}
export type IssueTriage = {
    read project: string,
    read issue: string,
    read revision: string,
    read current_column: string,
    read priority: string,
    read can_edit_priority: boolean,
    read priorities: { read [number]: string },
    read moves: { read [number]: IssueTriageMove },
    read proposals: { read [number]: IssueTriageProposal },
    read has_reason_slot: boolean,
    read feedback: IssueTriageFeedback?,
}
export type IssueTriageAction =
    | { read kind: "set_priority", read project: string, read issue: string, read priority: string }
    | { read kind: "move", read project: string, read issue: string, read to: string, read reason: string? }
    | { read kind: "confirm_proposal", read project: string, read issue: string, read move_id: string, read base: string }
    | { read kind: "refuse_proposal", read project: string, read issue: string, read move_id: string, read base: string }
