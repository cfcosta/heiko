
export type InspectorPlacement = "pane" | "drawer"
export type InspectorPoint = "inspector" | "pane"
export type InspectorPanelTab = {
    read id: string,
    read title: string,
    read owner: string,
    read point: InspectorPoint,
}
export type InspectorEventSummary = {
    read id: string,
    read text: string,
}
export type InspectorLimit = {
    read label: string,
    read value: string,
    read meter: string,
}
export type InspectorDetails = {
    read status: string,
    read turns: number,
    read model: string,
    read mode: string,
    read agent: string,
    read error: string?,
    read repositories: { read [number]: string },
    read tokens: string,
    read limits: { read [number]: InspectorLimit },
}
export type Inspector = {
    read revision: string,
    read run: string,
    read placement: InspectorPlacement,
    read open: boolean,
    read selected: string,
    read tabs: { read [number]: InspectorPanelTab },
    read details: InspectorDetails?,
    read events_open: boolean,
    read event_count: number,
    read events: { read [number]: InspectorEventSummary },
    read has_panel_body: boolean,
}
export type InspectorAction =
    | { read kind: "toggle" }
    | { read kind: "select", read section: string }
    | { read kind: "toggle_events" }
