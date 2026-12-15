export type PlanPluginField = {
    read name: string,
    read value: string,
}
export type PlanFieldItem = {
    read name: string,
    read value: string,
    read set_by: string?,
}
export type PlanStepItem = {
    read kind: string,
    read summary: string,
}
export type PlanApprovalChoice = {
    read id: string,
    read label: string,
    read version: string,
    read enabled: boolean,
}
export type PlanScreen = {
    read run: string,
    read revision: string,
    read plan_version: string,
    read found: boolean,
    read title: string,
    read status: string,
    read model: string,
    read turn: number,
    read plugin_fields: { read [number]: PlanPluginField },
    read plan_fields: { read [number]: PlanFieldItem },
    read steps: { read [number]: PlanStepItem },
    read has_plugin_steps: boolean,
    read approval: PlanApprovalChoice?,
}
export type PlanScreenAction =
    | { read kind: "approve", read run: string, read plan_version: string }
    | { read kind: "back_to_run", read run: string }
