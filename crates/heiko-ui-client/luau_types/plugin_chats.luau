export type PluginChatScopeOption = {
    read id: string,
    read label: string,
    read selected: boolean,
}
export type PluginChatRow = {
    read run_id: string,
    read revision: string,
    read title: string,
    read live: boolean,
}
export type PluginChats = {
    read revision: string,
    read entry: string?,
    read selected_scope: string,
    read scopes: { read [number]: PluginChatScopeOption },
    read chats: { read [number]: PluginChatRow },
    read can_write_plugin: boolean,
    read workspace_available: boolean,
    read notice: string?,
}
export type PluginChatsAction =
    | { read kind: "select_scope", read entry: string, read project_id: string }
    | { read kind: "open_chat", read run_id: string }
    | { read kind: "write_plugin" }
