export type PhonesAddressRow = {
    read id: string,
    read label: string,
    read ip: string,
    read active: boolean,
}
export type PhonesPairedRow = {
    read id: string,
    read revision: string,
    read name: string,
    read paired_at: string,
    read last_seen: string?,
}
export type PhonesManagement = {
    read revision: string,
    read allowed: boolean,
    read listening: string?,
    read error: string?,
    read addresses: { read [number]: PhonesAddressRow },
    read paired: { read [number]: PhonesPairedRow },
    read has_pairing_slot: boolean,
}
export type PhonesManagementAction =
    | { read kind: "set_allowed", read allowed: boolean }
    | { read kind: "listen_on", read id: string }
    | { read kind: "revoke", read id: string }
