export type ChatGptAccountPlacement = "setup" | "models"
export type ChatGptSignInPhase =
    | "idle"
    | "waiting"
    | "connected"
    | "plan_disabled"
    | "not_eligible"
    | "failed"
export type ChatGptAccountState = "plan" | "plan_disabled" | "signed_out"
export type ChatGptAccountRow = {
    read id: string,
    read revision: string,
    read label: string,
    read state: ChatGptAccountState,
    read active: boolean,
}
export type ChatGptAccount = {
    read revision: string,
    read placement: ChatGptAccountPlacement,
    read attempt: number,
    read phase: ChatGptSignInPhase,
    read summary: string,
    read active_account: string?,
    read error: string?,
    read ineligible_detail: string?,
    read accounts: { read [number]: ChatGptAccountRow },
    read can_sign_in: boolean,
    read can_enable_plan_use: boolean,
    read can_reauth: boolean,
    read can_cancel: boolean,
    read can_sign_out: boolean,
    read can_continue: boolean,
    read has_signin_slot: boolean,
}
export type ChatGptAccountAction =
    | { read kind: "sign_in", read account: string?, read consent: boolean }
    | { read kind: "cancel", read attempt: number }
    | { read kind: "switch", read id: string }
    | { read kind: "sign_out" }
    | { read kind: "continue" }
