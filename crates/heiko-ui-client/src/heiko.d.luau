--!strict
-- Type declarations for the heiko client Luau SDK (`require("heiko")`).

export type Action = { __heiko_action: "native" } | { [string]: any }
export type Piece = { piece: string, [string]: any }
export type Child = Piece | string
type Children = { read [number]: Child }

export type Overlay = {
	id: string,
	anchor: string,
	alternate_anchor: string?,
	label: string,
	kind: "popover" | "sheet" | "drawer",
	content: Piece,
}

export type SearchPalette = {
	header: Piece,
	results: Piece,
	selected: string?,
	previous: string?,
	next: string?,
}

export type WindowLayout = {
	piece: "window",
	body: Piece,
	overlays: { Overlay },
	search: SearchPalette?,
}

export type RunControls =
	{ kind: "idle" | "live" | "cancelling" | "offline" }
	| { kind: "ended", reason: string }

export type Tone = "neutral" | "good" | "warn" | "bad" | "info"

export type Style = {
	text: ("caption" | "body" | "heading" | "title" | "mono" | "figure" | "tool")?,
	tone: Tone?,
	spacing: ("none" | "small" | "normal" | "large")?,
	align: ("start" | "center" | "end" | "stretch")?,
	accessible_name: string?,
	disabled: boolean?,
	selected: boolean?,
	icon: string?,
	mark: string?,
	kbd: string?,
	badge: string?,
	variant: ("primary" | "secondary" | "ghost" | "danger" | "chip" | "tab" | "segment" | "pill" | "check" | "icon")?,
	justify: ("start" | "between" | "spread" | "end")?,
	surface: ("none" | "card" | "panel" | "inset" | "segmented" | "drop_zone" | "outline" | "table_head" | "table_row" | "step" | "step_now" | "step_bad" | "said" | "message" | "tabs" | "tab")?,
	grow: boolean?,
	max_width: number?,
	width: number?,
	meter: string?,
	stick_bottom: boolean?,
	reveal: string?,
	accent: string?,
}

export type InputOptions = {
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

-- Spans go from 0 to 1, in order and without an overlap.
export type TrackSpan = {
	from: number,
	to: number,
	label: string?,
	tone: Tone?,
	bare: boolean?,
}

export type TrackSpec = {
	key: string?,
	label: string,
	height: number,
	upright: boolean?,
	spans: { TrackSpan },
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
	rows: { VirtualRow },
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

export type Tab = "issues" | "active" | "chats" | "more"

export type Navigation = {
	tab: (tab: Tab) -> Action,
	search: (action: { kind: "open", row: string } | { kind: "close" }) -> Action,
	owner: (id: string) -> Action,
	run: (id: string) -> Action,
	go: (target: { route: string, [string]: any }) -> Action,
	back: (() -> Action)?,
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
	virtual_lists: { [string]: VirtualViewport },
	state: { [string]: any },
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

export type InferenceTarget = { kind: "app" } | { kind: "plugin", plugin: string }
export type InferenceOverride = { kind: "off" } | { kind: "model", model: string }

export type PickerOption = {
	choice: InferenceOverride?,
	label: string,
	detail: string?,
	selected: boolean,
}

export type ModelSelector = {
	target: InferenceTarget,
	title: string,
	current_label: string,
	options: { PickerOption }?,
}

export type AgentWakeTriggerRow = {
	kind_label: string,
	label: string,
	connection: string?,
	live: boolean?,
	next_check: string?,
	error: string?,
}

type ScheduledWake = {
	agent: string,
	id: string,
	name: string,
	repeats: boolean,
	note: string,
}

export type AgentWakeScheduledRow =
	(ScheduledWake & { status: ("confirming" | "pending")? })
	| (ScheduledWake & { status: "failed", error: string })

export type AgentWakes = {
	agent: string,
	agent_name: string,
	placement: "inspector_preview" | "full_page",
	total_count: number,
	can_go_back: boolean,
	triggers: { AgentWakeTriggerRow },
	scheduled: { AgentWakeScheduledRow },
}

export type ModelsPageRow = {
	id: string,
	model: string,
	label: string,
	provider: string,
	context: string,
	active: boolean,
}

export type ModelAccounts = {
	has_accounts: boolean,
	selectors: { ModelSelector },
}

export type ModelsPage = ModelAccounts & {
	revision: string,
	count: number,
	start: number,
	anchor_index: number?,
	rows: { [number]: ModelsPageRow },
	native_accounts: number,
	accounts_page: boolean,
	error: string?,
}

export type PluginStandingKind = "active" | "failing" | "disabled" | "broken"

export type PluginPackageSummary = {
	id: string,
	name: string,
	description: string,
	version: string?,
	standing: PluginStandingKind,
	source: "built_in" | "override" | "user",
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
	kind: "detail",
	package: PluginPackageSummary,
	broken_error: string?,
	steps_in: { string },
	reaches: { string },
	tests: { PluginTestRow },
	scopes: { { id: string, label: string, selected: boolean } },
	model_selector: ModelSelector?,
}

export type PluginOverview = {
	kind: "overview",
	overview_error: string?,
	active_count: number,
	failing_count: number,
	disabled_count: number,
	packages: { PluginPackageSummary },
}

export type PluginDetails = PluginOverview | PluginDetailView | {kind: "missing", name: string}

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
	owner_page: (spec: {
		id: string,
		title: string,
		body: any,
		editors: { any }?,
	}) -> { [string]: any },
	root: (spec: { id: string, render: (window: Window, nav: Navigation, bindings: any, children: RootChildren) -> Piece | WindowLayout, shortcuts: any? }) -> { [string]: any },
	text: (text: any) -> Piece,
	badge: (text: any, hot: boolean?) -> Piece,
	stack: (children: Children?) -> Piece,
	row: (children: Children?) -> Piece,
	dependency_layout: (
		members: { string },
		predecessors: (id: string) -> { string },
		complete: (id: string) -> boolean
	) -> GraphLayout,
	window: (body: Piece, overlays: { Overlay }, search: SearchPalette?) -> WindowLayout,
	with_header: (header: Child, content: Child) -> Piece,
	with_footer: (content: Child, footer: Child) -> Piece,
	split: (rail: Child, content: Child, width: number?, side: ("left" | "right")?) -> Piece,
	overlay: (spec: Overlay) -> Overlay,
	style: (content: Piece, style: Style) -> Piece,
	map: (piece: Piece, lift: (action: Action) -> Action) -> Piece,
	prose: (markdown: any, key: string?) -> Piece,
	code: (text: any, lang: string?, key: string?) -> Piece,
	rule: (key: string?) -> Piece,
	input: (key: string, label: string, field: string, opts: InputOptions?) -> Piece,
	graph: (spec: GraphSpec) -> Piece,
	track: (spec: TrackSpec) -> Piece,
	virtual_list: (spec: VirtualListSpec, viewport: VirtualViewport?) -> Piece,
	button: (label: any, binding: Action, key: string?) -> Piece,
	press: (content: Piece, button: Piece, selected: boolean?) -> Piece,
}

export type ClientSdk = {
	api: number,
	ui: HeikoUi,
	machine: (spec: MachineSpec) -> Machine,
}

return ({} :: any) :: ClientSdk
