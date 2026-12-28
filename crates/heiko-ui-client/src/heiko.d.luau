--!strict
-- Type declarations for the heiko client Luau SDK (`require("heiko")`).

export type Action = { __heiko_action: "native" } | { [string]: any }
export type Piece = { piece: string, [string]: any }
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

export type VirtualRow = {
	id: string,
	content: Piece,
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

export type VirtualSource = VirtualListSpec

export type VirtualViewport = {
	start: number,
	end_exclusive: number,
	revision: string,
	anchor: string?,
}

export type RootChildren = { [string]: Piece }

export type Navigation = {
	search: (action: { kind: "open", row: string } | { kind: "close" }) -> Action,
	route: { route: string, [string]: any },
	project: string?,
	go: (target: { route: string, [string]: any }) -> Action,
	back: (() -> Action)?,
	[string]: any,
}

export type PluginChats = {
	entry: string?,
	scopes: { { id: string, label: string, selected: boolean } },
	chats: { { id: string, title: string, run_id: string, [string]: any } },
	can_write_plugin: boolean?,
	workspace_available: boolean?,
	notice: string?,
	[string]: any,
}

export type DirenvRepoSetting = {
	repo_id: string,
	label: string,
	enabled: boolean?,
}

export type DirenvSettings = {
	direnv_available: boolean,
	rows: { DirenvRepoSetting },
	has_review_slot: boolean,
}

type DirenvPrompt = {
	repo: string,
	review: {repo:string,run:string,revision:string},
}

export type DirenvContributions = {
	banner: {kind: "none"} | {kind: "loading"} | {kind: "failed", exit_code: string, output_preview: string, run_id: string},
	composer_pending: DirenvPrompt?,
	inbox_pending: { DirenvPrompt },
	has_review_slot: boolean,
}

export type Window = {
	viewport: { width: number, height: number, compact: boolean? },
	navigation: Navigation,
	virtual_lists: { [string]: VirtualViewport },
	state: { [string]: any }?,
	settings: { [string]: any }?,
	plugin_chats: PluginChats?,
	[string]: any,
}

export type StatusLine = {
	text: string,
	detail: string?,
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
	initial: MachineState,
	shape: (self: Machine, state: any) -> (boolean, string?),
	is: (self: Machine, state: any, tag: string) -> boolean,
	tags: (self: Machine) -> { string },
	events: (self: Machine) -> { string },
	handles: (self: Machine, state: any, event: string) -> boolean,
	step: (self: Machine, state: MachineState?, event: MachineEvent) -> (MachineState, { MachineEffect }),
}

export type SettingsStore = {
	global: { [string]: { [string]: any } }?,
	projects: { [string]: { [string]: { [string]: any } } }?,
}

export type SettingsPatchAction = {
	kind: "settings_patch",
	namespace: string,
	patch: { [string]: any },
	unset: { string }?,
	project: string?,
}

export type HeikoSettings = {
	namespace: (window: any, namespace: string, project: string?) -> { [string]: any },
	get: (window: any, namespace: string, key: string?, default_value: any?, project: string?) -> any,
	set: (namespace: string, patch: { [string]: any }, project: string?) -> SettingsPatchAction,
	reset: (namespace: string, keys: string | { string }, project: string?) -> SettingsPatchAction,
}

export type PickerOption = {
	kind: "auto" | "app_default" | "off" | "model",
	model: string?,
	label: string,
	detail: string?,
	selected: boolean,
}

export type AppModelSelector = {
	current_label: string,
	open: boolean,
	options: { [number]: PickerOption },
}

export type PluginModelSelector = {
	plugin: string,
	title: string,
	current_label: string,
	open: boolean,
	options: { [number]: PickerOption },
}

export type ModelsPageRow = {
	id: string,
	model: string,
	label: string,
	provider: string,
	context: string,
	active: boolean,
}

export type ModelsPage = {
	revision: string,
	count: number,
	start: number,
	anchor_index: number?,
	rows: { [number]: ModelsPageRow },
	has_accounts: boolean,
	app_model: AppModelSelector,
	plugin_models: { [number]: PluginModelSelector },
	error: string?,
}

export type PluginStandingKind = "active" | "failing" | "disabled" | "broken"

export type PluginPackageSummary = {
	id: string,
	revision: string,
	name: string,
	description: string,
	version: string?,
	standing: PluginStandingKind,
	standing_label: string,
	keeps_earlier: boolean,
	overrides_built_in: boolean,
	built_in: boolean,
	passed_tests: number,
	failed_tests: number,
	total_tests: number,
}

export type PluginTestRow = {
	id: string,
	file: string,
	name: string,
	passed: boolean,
	error: string?,
	expanded: boolean,
}

export type PluginDetailView = {
	package: PluginPackageSummary?,
	broken_error: string?,
	steps_in: { [number]: string },
	reaches: { [number]: string },
	tests: { [number]: PluginTestRow },
	has_settings_slot: boolean,
	model_selector: PluginModelSelector?,
	missing_entry: string?,
}

export type HeikoUi = {
	contributions: (entries: { any }) -> { any },
	run_status: (spec: { id: string, render: (props: any) -> StatusLine? }) -> { [string]: any },
	status_line: (text: string, detail: string?) -> StatusLine,
	replace: {
		composer: (spec: { id: string, wraps: string?, render: (props: any, base: any) -> any }) -> { [string]: any },
	},
	row_editor: (spec: {
		id: string,
		label: string?,
		component: any,
		input_fields: { [string]: string },
		edit: any,
	}) -> { [string]: any },
	project_page: (spec: {
		id: string,
		title: string,
		body: any,
		editors: { any }?,
	}) -> { [string]: any },
	root: (spec: { id: string, render: (window: any, children: any, nav: any) -> Piece, shortcuts: any? }) -> { [string]: any },
	text: (text: any) -> Piece,
	badge: (text: any, hot: boolean?) -> Piece,
	stack: (children: { Child }?) -> Piece,
	row: (children: { Child }?) -> Piece,
	dependency_layout: (
		members: { string },
		predecessors: (id: string) -> { string },
		complete: (id: string) -> boolean
	) -> GraphLayout,
	window: (body: Piece, overlays: { any }, search: any?) -> Piece,
	with_header: (header: Child, content: Child) -> Piece,
	with_footer: (content: Child, footer: Child) -> Piece,
	split: (rail: Child, content: Child, width: number?, side: ("left" | "right")?) -> Piece,
	overlay: (spec: { [string]: any }) -> { [string]: any },
	style: (content: Piece, style: Style) -> Piece,
	prose: (markdown: any, key: string?) -> Piece,
	code: (text: any, lang: string?, key: string?) -> Piece,
	rule: (key: string?) -> Piece,
	input: (key: string, label: string, field: string, opts: InputOptions?) -> Piece,
	graph: (spec: GraphSpec) -> Piece,
	virtual_list: (spec: VirtualListSpec, viewport: VirtualViewport?) -> Piece,
	button: (label: any, binding: Action, key: string?) -> Piece,
}

export type ClientSdk = {
	api: number,
	ui: HeikoUi,
	settings: HeikoSettings,
	machine: (spec: MachineSpec) -> Machine,
}

return ({} :: any) :: ClientSdk
