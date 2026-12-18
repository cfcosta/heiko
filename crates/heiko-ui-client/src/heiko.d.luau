--!strict
-- Type declarations for the heiko client Luau SDK (`require("heiko")`).

export type Action = { read __heiko_action: "native" } | { [string]: any }
export type Piece = { read piece: string, [string]: any }
export type Child = Piece | string

export type Tone = "neutral" | "good" | "warn" | "bad" | "info"

export type Style = {
	text: ("caption" | "body" | "heading" | "title" | "mono")?,
	tone: Tone?,
	spacing: ("none" | "small" | "normal" | "large")?,
	align: ("start" | "center" | "end")?,
	accessible_name: string?,
	disabled: boolean?,
	selected: boolean?,
	icon: string?,
	mark: string?,
	kbd: string?,
	badge: string?,
	variant: ("primary" | "secondary" | "ghost" | "danger" | "chip" | "tab" | "segment" | "pill" | "check")?,
	justify: ("start" | "between" | "end")?,
	surface: ("none" | "card" | "panel" | "inset" | "segmented" | "drop_zone" | "table_head")?,
	grow: boolean?,
	max_width: number?,
	meter: string?,
}

export type InputOptions = {
	secret: boolean?,
	placeholder: string?,
	submit: Action?,
}

export type GraphNode = {
	id: string,
	label: string,
	x: number,
	y: number,
	tone: Tone?,
	focus: boolean?,
	binding: Action?,
}

export type GraphLayout = {
	nodes: { GraphNode },
	edges: { { string } },
	done: number,
	total: number,
}

export type GraphSpec = {
	key: string?,
	height: number?,
	nodes: { GraphNode }?,
	edges: { { string } }?,
}

export type VirtualListPage = {
	revision: string,
	rows: { any },
}

export type VirtualListSpec = {
	key: string?,
	count: number,
	revision: string,
	row_height: number?,
	locate: (anchor: string) -> number?,
	read_rows: (start: number, length: number) -> VirtualListPage,
}

export type VirtualViewport = {
	start: number,
	end_exclusive: number,
	revision: string,
	anchor: string?,
}

export type StatusLine = {
	read text: string,
	read detail: string?,
}

export type MachineState = { [string]: any }
export type MachineEvent = { event: string, [string]: any }
export type MachineEffect = string | { any }
export type MachineArm = (state: MachineState, event: MachineEvent) -> (MachineState, { MachineEffect }?)

export type MachineSpec = {
	states: { [string]: { string } },
	initial: MachineState,
	on: { [string]: { [string]: MachineArm } },
	effects: { string }?,
	strict: boolean?,
	tag: string?,
}

export type Machine = {
	read initial: MachineState,
	read shape: (self: Machine, state: any) -> (boolean, string?),
	read is: (self: Machine, state: any, tag: string) -> boolean,
	read tags: (self: Machine) -> { string },
	read events: (self: Machine) -> { string },
	read handles: (self: Machine, state: any, event: string) -> boolean,
	read step: (self: Machine, state: MachineState?, event: MachineEvent) -> (MachineState, { MachineEffect }),
}

export type SettingsStore = {
	read global: { read [string]: { read [string]: any } }?,
	read projects: { read [string]: { read [string]: { read [string]: any } } }?,
}

export type SettingsPatchAction = {
	read kind: "settings_patch",
	read namespace: string,
	read patch: { [string]: any },
	read unset: { string }?,
	read project: string?,
}

export type HeikoSettings = {
	read namespace: (window: any, namespace: string, project: string?) -> { [string]: any },
	read get: (window: any, namespace: string, key: string?, default_value: any?, project: string?) -> any,
	read set: (namespace: string, patch: { [string]: any }, project: string?) -> SettingsPatchAction,
	read reset: (namespace: string, keys: string | { string }, project: string?) -> SettingsPatchAction,
}

export type PickerOption = {
	read kind: "auto" | "app_default" | "off" | "model",
	read model: string?,
	read label: string,
	read detail: string?,
	read selected: boolean,
}

export type AppModelSelector = {
	read current_label: string,
	read open: boolean,
	read options: { read [number]: PickerOption },
}

export type PluginModelSelector = {
	read plugin: string,
	read title: string,
	read current_label: string,
	read open: boolean,
	read options: { read [number]: PickerOption },
}

export type ModelsPageRow = {
	read id: string,
	read model: string,
	read label: string,
	read provider: string,
	read context: string,
	read active: boolean,
}

export type ModelsPage = {
	read revision: string,
	read count: number,
	read start: number,
	read anchor_index: number?,
	read rows: { read [number]: ModelsPageRow },
	read has_accounts: boolean,
	read app_model: AppModelSelector,
	read plugin_models: { read [number]: PluginModelSelector },
	read error: string?,
}

export type PluginStandingKind = "active" | "failing" | "disabled" | "broken"

export type PluginPackageSummary = {
	read id: string,
	read revision: string,
	read name: string,
	read description: string,
	read version: string?,
	read standing: PluginStandingKind,
	read standing_label: string,
	read keeps_earlier: boolean,
	read overrides_built_in: boolean,
	read built_in: boolean,
	read passed_tests: number,
	read failed_tests: number,
	read total_tests: number,
}

export type PluginTestRow = {
	read id: string,
	read file: string,
	read name: string,
	read passed: boolean,
	read error: string?,
	read expanded: boolean,
}

export type PluginDetailView = {
	read package: PluginPackageSummary?,
	read broken_error: string?,
	read steps_in: { read [number]: string },
	read reaches: { read [number]: string },
	read tests: { read [number]: PluginTestRow },
	read has_settings_slot: boolean,
	read model_selector: PluginModelSelector?,
	read missing_entry: string?,
}

export type HeikoUi = {
	read contributions: (entries: { any }) -> { any },
	read run_status: (spec: { id: string, render: (props: any) -> StatusLine? }) -> { [string]: any },
	read status_line: (text: string, detail: string?) -> StatusLine,
	read replace: {
		read composer: (spec: { id: string, wraps: string?, render: (props: any, base: any) -> any }) -> { [string]: any },
	},
	read row_editor: (spec: {
		id: string,
		label: string?,
		component: any,
		input_fields: { [string]: string },
		edit: any,
	}) -> { [string]: any },
	read project_page: (spec: {
		id: string,
		title: string,
		body: any,
		editors: { any }?,
	}) -> { [string]: any },
	read root: (spec: { id: string, render: (window: any, children: any, nav: any) -> Piece, shortcuts: any? }) -> { [string]: any },
	read text: (text: any) -> Piece,
	read badge: (text: any, hot: boolean?) -> Piece,
	read stack: (children: { Child }?) -> Piece,
	read row: (children: { Child }?) -> Piece,
	read dependency_layout: (
		members: { string },
		predecessors: (id: string) -> { string },
		complete: (id: string) -> boolean
	) -> GraphLayout,
	read window: (body: Piece, overlays: { any }, search: any?) -> Piece,
	read with_header: (header: Child, content: Child) -> Piece,
	read with_footer: (content: Child, footer: Child) -> Piece,
	read split: (rail: Child, content: Child, width: number?, side: ("left" | "right")?) -> Piece,
	read overlay: (spec: { [string]: any }) -> { [string]: any },
	read style: (content: Piece, style: Style) -> Piece,
	read prose: (markdown: any, key: string?) -> Piece,
	read code: (text: any, lang: string?, key: string?) -> Piece,
	read rule: (key: string?) -> Piece,
	read input: (key: string, label: string, field: string, opts: InputOptions?) -> Piece,
	read graph: (spec: GraphSpec) -> Piece,
	read virtual_list: (spec: VirtualListSpec, viewport: VirtualViewport?) -> Piece,
	read button: (label: any, binding: Action, key: string?) -> Piece,
}

export type ClientSdk = {
	read api: number,
	read ui: HeikoUi,
	read settings: HeikoSettings,
	read machine: (spec: MachineSpec) -> Machine,
}

return ({} :: any) :: ClientSdk
