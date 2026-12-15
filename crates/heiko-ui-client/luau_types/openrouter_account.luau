export type OpenRouterPlacement = "setup" | "models"
export type OpenRouterSignInPhase = "idle" | "waiting" | "connected" | "failed"
export type OpenRouterAccountRow = {
    read id: string,
    read revision: string,
    read label: string,
    read detail: string?,
    read active: boolean,
    read signed_in: boolean,
}
export type OpenRouterAccountView = {
    read revision: string,
    read placement: OpenRouterPlacement,
    read attempt: number,
    read phase: OpenRouterSignInPhase,
    read summary: string,
    read error: string?,
    read accounts: { read [number]: OpenRouterAccountRow },
    read can_sign_in: boolean,
    read can_cancel: boolean,
    read can_sign_out: boolean,
    read has_signin_slot: boolean,
}
export type OpenRouterAccountAction =
    | { read kind: "sign_in" }
    | { read kind: "cancel", read attempt: number }
    | { read kind: "switch", read id: string }
    | { read kind: "sign_out" }
