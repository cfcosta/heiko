export type GoogleAccountPlacement = "setup" | "models"
export type GoogleSignInPhase = "unconfigured" | "idle" | "waiting" | "connected" | "failed"
export type GoogleAccountRow = {
    read id: string,
    read revision: string,
    read label: string,
    read active: boolean,
    read signed_in: boolean,
}
export type GoogleAccount = {
    read revision: string,
    read placement: GoogleAccountPlacement,
    read attempt: number,
    read configured: boolean,
    read phase: GoogleSignInPhase,
    read summary: string,
    read error: string?,
    read accounts: { read [number]: GoogleAccountRow },
    read can_sign_in: boolean,
    read can_retry_force_consent: boolean,
    read can_cancel: boolean,
    read can_sign_out: boolean,
    read has_signin_slot: boolean,
}
export type GoogleAccountAction =
    | { read kind: "sign_in", read force_consent: boolean }
    | { read kind: "cancel", read attempt: number }
    | { read kind: "switch", read id: string }
    | { read kind: "sign_out" }
