export type McpActionsScope =
    | { read kind: "global" }
    | { read kind: "project", read project: string }
export type McpRowCapabilities = {
    read server_id: string,
    read name: string,
    read scope: McpActionsScope,
    read entry_hash: string,
    read enabled: boolean,
    read signed_in: boolean,
    read can_remove: boolean,
    read can_toggle: boolean,
    read can_connect: boolean,
    read can_authorize: boolean,
}
export type McpPendingRemoval = {
    read server_id: string,
    read name: string,
    read scope: McpActionsScope,
    read entry_hash: string,
    read revision: string,
}
export type McpActions = {
    read scope: McpActionsScope,
    read revision: string,
    read offline: boolean,
    read rows: { read [number]: McpRowCapabilities },
    read pending_removal: McpPendingRemoval?,
}
export type McpActionsAction =
    | {
        read kind: "arm_remove",
        read server_id: string,
        read scope: McpActionsScope,
        read revision: string,
    }
    | {
        read kind: "confirm_remove",
        read server_id: string,
        read name: string,
        read scope: McpActionsScope,
        read entry_hash: string,
        read revision: string,
    }
    | {
        read kind: "cancel_remove",
        read scope: McpActionsScope,
        read revision: string,
    }
    | {
        read kind: "connect",
        read server_id: string,
        read scope: McpActionsScope,
        read revision: string,
    }
    | {
        read kind: "authorize",
        read server_id: string,
        read scope: McpActionsScope,
        read revision: string,
    }
    | {
        read kind: "toggle_enable",
        read server_id: string,
        read scope: McpActionsScope,
        read enabled: boolean,
        read revision: string,
    }
