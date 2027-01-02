-- Type declarations for heiko Luau plugins and tests (`heiko-plugin types`).
-- Load in luau-lsp via `--definitions=heiko.d.luau` or workspace settings.

type JsonValue = nil | boolean | number | string | { [string]: any } | { any }

type Tone = "neutral" | "good" | "warn" | "bad" | "info"
type Accent = "orange" | "teal" | "yellow" | "cyan" | "blue" | "sky" | "purple" | "green"
type ToolKind = "look" | "search" | "change" | "run" | "reach" | "people"
type ButtonKind = "primary" | "plain" | "ghost"
type ButtonSize = "small" | "medium" | "large"
type GapSize = "small" | "medium" | "large"
type State = "working" | "done" | "met" | "stopped" | "ask" | "ready" | "flagged" | "held" | "goal" | "idle"
type BarsLook = "calm" | "hot"
type BarLabel = { at: number, text: string }
type Opens = { page: string?, plugin: string?, params: { [string]: any }? }
type StepState = "done" | "running" | "failed" | "waits" | "stopped"

type Command = {
	op: string,
	args: any,
}

type AllReply = { ok: true, values: { any } } | { ok: false, error: string }

type SecretRef = {
	["$secret"]: string,
	prefix: string?,
}

type Now = {
	unix: number,
	iso: string,
	weekday: string,
	["local"]: string,
	offset: number,
	ms: number,
}

type ModelInfo = {
	id: string,
	family: string,
	efforts: { string },
}

type OwnerEnv = { id: string, name: string }
type Checkout = { id: string, name: string }

type Session = { id: string, checkout: Checkout? }
type TurnEnv = Session & {
	model: string,
	turn: number,
	call: string?,
}
type ActionEnv = Session & { live: boolean }

export type HookEnv = {
	decide: boolean,
	now: Now,
	settings: { [string]: any },
	models: { ModelInfo },
	drafts: { [string]: string }?,
	-- The session model seen by the device that sent this action.
	seen: any?,
} & (
	{ owner: nil, run: nil }
	| { owner: OwnerEnv, run: nil }
	| { owner: OwnerEnv, run: TurnEnv | ActionEnv }
)

type UiPiece = {
	piece: string,
	[string]: any,
}

type UiChild = UiPiece | string

type ReceiptPart = {
	part: string,
	[string]: any,
}

type StepForm = {
	form: string,
	[string]: any,
}

type ToolStep = {
	subject: string?,
	receipt: { ReceiptPart }?,
	body: StepForm?,
	action: string?,
}

type HttpRequest = {
	method: string?,
	url: string,
	headers: { [string]: string | SecretRef }?,
	body: (string | SecretRef)?,
	timeout: number?,
	keep: { secret: string, from: string }?,
}

type HttpResponse = {
	status: number,
	headers: { [string]: string }?,
	body: string?,
	json: any,
	truncated: boolean?,
	kept: boolean?,
}

type GithubRateLimit = {
	remaining: number?,
	reset: number?,
	poll_interval: number?,
}

type GithubRequest = {
	method: string?,
	path: string,
	query: { [string]: string | number | boolean }?,
	headers: { [string]: string }?,
	body: any?,
	cache: boolean?,
	background: boolean?,
	timeout: number?,
}

type GithubResponse = {
	status: number,
	headers: { [string]: string },
	body: string,
	json: any,
	truncated: boolean,
	cached: boolean,
	rate_limit: GithubRateLimit,
}

type GithubLogRequest = {
	repo: string,
	job_id: number,
	tail_lines: number?,
	timeout: number?,
}

type GithubLogResponse = {
	text: string,
	total_lines: number,
	truncated: boolean,
}

type InferRequest = {
	task: string | { string },
	context: any?,
	schema: { [string]: any }?,
	effort: string?,
	model: string?,
	instructions: string?,
	messages: { { role: "user" | "assistant", text: string | { string } } }?,
	conversation: (boolean | number)?,
	tools: { string | { name: string, description: string?, parameters: { [string]: any }?, call: (args: any, model: any, env: HookEnv) -> any } }?,
	wait_for: { string }?,
	rounds: number?,
}

type InferEnvelope = {
	ok: boolean,
	value: any?,
	error: string?,
	reason: string?,
}

type DecideRequest = {
	state: any?,
	state_json: string?,
	questions: { [string]: { kind: string, question: string, [string]: any } },
}

type StoreCommitSpec = {
	expect: { [string]: any }?,
	put: { [string]: any }?,
	delete: { string }?,
}

type StoreEntry = {
	key: string,
	value: any,
}

type StoreListOpts = {
	from: string?,
	to: string?,
	limit: number?,
	reverse: boolean?,
}

type StoreSearchOpts = {
	regex: boolean?,
	limit: number?,
}

type StoreSearchHit = {
	key: string,
	value: any,
	score: number?,
}

type StoreTx = {
	get: (key: string) -> any,
	list: (prefix: string?) -> { StoreEntry },
	put: (key: string, value: any) -> (),
	delete: (key: string) -> (),
	bump: (key: string?, by: number?) -> number,
}

type StoreHandle = {
	get: (key: string) -> any,
	get_many: (keys: { string }) -> { [string]: any },
	list: (prefix: string?, opts: StoreListOpts?) -> { StoreEntry },
	search: (prefix: string, query: string, opts: StoreSearchOpts?) -> { StoreSearchHit },
	put: (key: string, value: any) -> (),
	delete: (key: string) -> (),
	commit: (spec: StoreCommitSpec) -> boolean,
	transact: (fn: (tx: StoreTx) -> ...any, opts: { attempts: number? }?) -> ...any,
	bump: (key: string?, by: number?) -> number,
}

type HeikoStore = StoreHandle & {
	app: StoreHandle,
	of: (owner: string) -> StoreHandle,
	owners: () -> { string },
}

type SearchHit = {
	id: string,
	score: number,
	snippet: string?,
}

type SearchScopeOpts = {
	namespace: string?,
}

type SearchQueryOpts = {
	limit: number?,
	fields: { string }?,
	namespace: string?,
	filter: { [string]: string | number | boolean | { string | number | boolean } }?,
}

type SearchDoc = {
	id: string,
	fields: string | { [string]: any },
}

type SearchHandle = {
	upsert: (id: string, fields: string | { [string]: any }, opts: SearchScopeOpts?) -> (),
	delete: (id: string, opts: SearchScopeOpts?) -> (),
	clear: (opts: (string | SearchScopeOpts)?) -> (),
	reindex: (docs: { SearchDoc }, opts: SearchScopeOpts?) -> (),
	query: (text: string, opts: SearchQueryOpts?) -> { SearchHit },
	query_at: (revision: number, build: () -> { SearchDoc }, text: string, opts: SearchQueryOpts?) -> { SearchHit },
	namespace: (name: string) -> SearchHandle,
}

type HeikoSearch = SearchHandle & {
	app: SearchHandle,
	of: (owner: string) -> SearchHandle,
}

type HeikoText = {
	is_space: (code: number) -> boolean,
	trim: (s: string) -> string,
	trim_start: (s: string) -> string,
	trim_end: (s: string) -> string,
	blank: (s: string?) -> boolean,
	one_line: (s: string) -> string,
	first_line: (s: string?) -> string,
	lines: (s: string) -> { string },
	starts_with: (s: string?, prefix: string?) -> boolean,
	ends_with: (s: string?, suffix: string?) -> boolean,
	prefix: (s: string, chars: number) -> (string, boolean),
	tail: (s: string, chars: number) -> string,
	cut: (s: string, chars: number) -> string,
	cut_bytes: (s: string, max_bytes: number) -> (string, boolean),
	clip: (s: string, head: number?, tail: number?) -> string,
	codes: (s: string) -> { number },
	escape_rich: (s: any) -> string,
	strip_ansi: (s: string?) -> string,
	list: (items: { any }?) -> string,
}

-- What a test runner's output says; the test harness is `heiko.test`.
type HeikoTests = {
	summary: (s: any) -> { passed: number, total: number }?,
}

type HeikoCount = {
	plural: (n: number, one: string, many: string?) -> string,
	tokens: (n: number) -> string,
}

type HeikoValues = {
	count: (map: { [any]: any }) -> number,
	copy: <T>(value: T) -> T,
	shallow_copy: <T>(value: T) -> T,
	copy_list: <T>(list: { T }?) -> { T },
	same: (a: any, b: any) -> boolean,
	same_entries: (a: any, b: any) -> boolean,
	is_array: (value: any) -> boolean,
	contains: (list: { any }?, value: any) -> boolean,
	opt: <T>(value: T?) -> T?,
	strip_nulls: (value: any) -> any,
	sorted_keys: (map: { [any]: any }?) -> { any },
}

type HeikoFiles = {
	read: (path: string, opts: { bytes: boolean?, limit: number?, offset: number?, lossy: boolean? }?) -> string,
	list: (path: string) -> { { name: string, dir: boolean, size: number } },
	image: (path: string) -> { size: number, mime: string?, width: number?, height: number? },
	frontmatter: (path: string) -> { keys: { { key: string, kind: string, text: string } }?, body: string?, error: string? },
	roots: () -> { [string]: string },
	remote: (path: string) -> { url: string, normalized: string }?,
	-- decode_path removed
	write: (path: string, text: string) -> (),
	remove: (path: string) -> (),
	rename: (from: string, to: string) -> (),
	mkdir: (path: string) -> (),
	normalize_remote: (url: string?) -> string?,
}

type HeikoHttp = {
	request: (request: HttpRequest) -> (HttpResponse?, string?),
}

type HeikoGithub = {
	PER_PAGE: number,
	MAX_PAGES: number,
	encode: (value: any) -> string,
	encode_query: (params: { [string]: any }?) -> string,
	next_link: (link_header: string?) -> string?,
	parse_ref: (text: string?, default_repo: string?) -> { repo: string?, number: number, kind: string? }?,
	format_ref: (repo: string, number: number) -> string,
	remote_to_repo: (url: string?) -> string?,
	parse_tasks: (body: string?) -> { { text: string, done: boolean, line: number } },
	toggle_task: (body: string, index: number, done: boolean) -> (string, boolean),
	rest: (method: string, path: string, opts: { [string]: any }?) -> (GithubResponse?, any?),
	pages: (path: string, opts: { [string]: any }?) -> ({ any }?, any?, { pages: number, truncated: boolean, rate_limit: GithubRateLimit }?),
	graphql: (query: string, vars: { [string]: any }?, opts: { [string]: any }?) -> (any?, any?),
	graphql_pages: (query: string, vars: { [string]: any }?, opts: { [string]: any }) -> ({ any }?, any?, { pages: number, truncated: boolean }?),
	download_log: (repo: string, job_id: number, opts: { tail_lines: number?, timeout: number? }?) -> (GithubLogResponse?, any?),
	fake: (seed: { [string]: any }?) -> { [string]: any },
	issues: {
		list: (repo: string, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		get: (repo: string, number: number, opts: { [string]: any }?) -> ({ [string]: any }?, any?),
		comments: (repo: string, number: number, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		create: (repo: string, spec: { title: string, body: string?, labels: { string }?, assignees: { string }? }) -> ({ [string]: any }?, any?),
		update: (repo: string, number: number, patch: { [string]: any }) -> ({ [string]: any }?, any?),
		comment: (repo: string, number: number, body: string) -> ({ [string]: any }?, any?),
		add_labels: (repo: string, number: number, labels: { string }) -> ({ string }?, any?),
		remove_label: (repo: string, number: number, label: string) -> ({ string }?, any?),
		close: (repo: string, number: number, opts: { reason: string?, comment: string? }?) -> ({ [string]: any }?, any?),
	},
	pulls: {
		list: (repo: string, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		get: (repo: string, number: number, opts: { [string]: any }?) -> ({ [string]: any }?, any?),
		files: (repo: string, number: number, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		reviews: (repo: string, number: number, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		comments: (repo: string, number: number, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		comment: (repo: string, number: number, body: string) -> ({ [string]: any }?, any?),
	},
	actions: {
		workflows: (repo: string, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		runs: (repo: string, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		run: (repo: string, run_id: number, opts: { [string]: any }?) -> ({ [string]: any }?, any?),
		jobs: (repo: string, run_id: number, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		job_logs: (repo: string, job_id: number, opts: { tail_lines: number?, timeout: number? }?) -> (GithubLogResponse?, any?),
		run_logs: (repo: string, run_id: number, opts: { failed_only: boolean?, max_jobs: number?, tail_lines: number?, timeout: number? }?) -> ({ [number]: any }?, any?),
		dispatch: (repo: string, workflow: string | number, opts: { ref: string, inputs: { [string]: any }? }) -> ({ [string]: any }?, any?),
		rerun: (repo: string, run_id: number, opts: { failed_only: boolean? }?) -> ({ [string]: any }?, any?),
		cancel: (repo: string, run_id: number) -> ({ [string]: any }?, any?),
	},
	repos: {
		get: (repo: string, opts: { [string]: any }?) -> ({ [string]: any }?, any?),
		releases: (repo: string, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		commits: (repo: string, opts: { [string]: any }?) -> ({ [number]: any }?, any?),
		compare: (repo: string, base: string, head: string, opts: { [string]: any }?) -> ({ [string]: any }?, any?),
	},
	search: {
		issues: (query: string, opts: { sort: string?, order: string?, limit: number? }?) -> ({ [string]: any }?, any?),
	},
}

type HeikoSchema = {
	string: (description: (string | { [string]: any })?, opts: { [string]: any }?) -> { [string]: any },
	integer: (description: (string | { [string]: any })?, opts: { [string]: any }?) -> { [string]: any },
	number: (description: (string | { [string]: any })?, opts: { [string]: any }?) -> { [string]: any },
	boolean: (description: (string | { [string]: any })?, opts: { [string]: any }?) -> { [string]: any },
	enum: (values: { string }, description: string?) -> { [string]: any },
	array: (items: { [string]: any }, description: (string | { [string]: any })?, opts: { [string]: any }?) -> { [string]: any },
	object: (properties: { [string]: any }?, required: { string }?, opts: { [string]: any }?) -> { [string]: any },
	empty: () -> { [string]: any },
}

type HeikoArgs = {
	trim: (value: any) -> string,
	need_string: (tbl: any, key: string, message: string?) -> string,
	opt_string: (tbl: any, key: string, fallback: string?) -> string?,
	opt_bool: (tbl: any, key: string, fallback: boolean?) -> boolean,
	opt_int: (tbl: any, key: string, opts: { min: number?, max: number?, default: number? }?) -> number?,
	string_list: (value: any, label: string?) -> { string },
}

type HeikoTime = {
	SOONEST: number,
	FURTHEST: number,
	format: (at: number) -> string,
	parse: (text: string) -> number?,
	duration: (text: string) -> number?,
	parse_duration: (text: string?) -> number?,
	valid_wake_name: (name: string?) -> boolean,
	check_horizon: (
		at: number,
		now: number,
		shown: (string | number | (at: number) -> string)?,
		check_soonest: boolean?
	) -> string?,
}

type HeikoDecide = {
	valid_p: (p: any) -> boolean,
	ask: (request: DecideRequest) -> ({ [string]: any }?, number | string),
	scores: (request: DecideRequest, ids: { string }) -> ({ number }?, number | string),
	scores_all: (items: { { request: DecideRequest, ids: { string } } }) -> { { scores: { number }?, cost: number, error: string? } },
}

type HeikoCompaction = {
	window_of: (
		view: { window: number?, [string]: any }?,
		settings: { window: number?, [string]: any }?
	) -> number?,
	overfull: (tokens: number, window: number?, reserve: number?) -> boolean,
	backoff_turn: (turn: number, failures: number, max_backoff: number?) -> number,
	cut_tail: (
		messages: { { [string]: any } },
		keep_tokens: number
	) -> { first_kept: number, split: boolean, turn_start: number? },
	format_call_args: (call: { args: { [string]: any }?, order: { string }?, json: string?, [string]: any }) -> string,
	format_call_json: (call: { args: { [string]: any }?, order: { string }?, json: string?, [string]: any }) -> string,
	transcript: (
		messages: { { [string]: any } }?,
		opts: {
			user_label: string?,
			assistant_label: string?,
			thinking: boolean?,
			thinking_label: string?,
			calls_label: string?,
			per_call_label: string?,
			result_label: string?,
			result_chars: number?,
			truncated: ((more: number) -> string)?,
		}?
	) -> string,
}

type CmdStore = {
	get: (key: string) -> Command,
	get_many: (keys: { string }) -> Command,
	list: (prefix: string?, opts: StoreListOpts?) -> Command,
	search: (prefix: string, query: string, opts: StoreSearchOpts?) -> Command,
	put: (key: string, value: any) -> Command,
	delete: (key: string) -> Command,
	commit: (spec: StoreCommitSpec) -> Command,
}

type CmdSearch = {
	upsert: (id: string, fields: string | { [string]: any }, opts: SearchScopeOpts?) -> Command,
	delete: (id: string, opts: SearchScopeOpts?) -> Command,
	clear: (opts: (string | SearchScopeOpts)?) -> Command,
	reindex: (docs: { SearchDoc }, opts: SearchScopeOpts?) -> Command,
	query: (text: string, opts: SearchQueryOpts?) -> Command,
}

type AgentRequest = { sender: string, key: string }
type AgentBrief = { title: string, description: string?, criteria: { string }? }
type WorkReport = { kind: "candidate", summary: string, evidence: { string } }
	| { kind: "blocked", reason: string }
type WorkDecision = { kind: "accept", findings: { string }, answer: string }
	| { kind: "reject", reason: string }
type AgentFiles = { [string]: string }
type AppTarget = { app: string, version: string }

-- A draft stamp binds the files to the activation they were edited against.
-- Installed app controls instead address a specific rendered version.
type WorkspaceCommand =
	{ op: "list" }
	| { op: "read", app: string? }
	| { op: "save", revision: { stamp: string, app: string? }, files: AgentFiles }

type ProgramCommand =
	{ op: "read" }
	| { op: "test" | "publish", stamp: string }
	| { op: "revert", version: string }

type AppCommand =
	{ op: "list" }
	| { op: "read", app: string }
	| { op: "test" | "publish", app: string, stamp: string }
	| { op: "press", target: AppTarget, page: number, button: number, fields: { [string]: string }? }
	| ({ op: "revert" } & AppTarget)

type PullAction =
	{ kind: "prepare" }
	| { kind: "open", proposal: string }
	| { kind: "merge", number: number, head_sha: string }

type Weekday = "Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun"
type TimerAction = "wake" | "notify"
type SchedulePlan =
	{ name: string, note: string, action: TimerAction, at: string, days: { Weekday } }
	| { name: string, note: string, action: TimerAction, at: string }
	| { name: string, note: string, action: TimerAction, on: string }
	| { name: string, note: string, action: TimerAction, every: string }
	| { name: string, note: string, action: TimerAction, ["in"]: string }

export type HeikoCmd = {
	store: CmdStore,
	app_store: CmdStore,
	stores: (owner: string) -> CmdStore,
	owners: () -> Command,
	search: CmdSearch,
	app_search: CmdSearch,
	searches: (owner: string) -> CmdSearch,
	files: {
		read: (path: string, opts: { bytes: boolean?, limit: number?, offset: number?, lossy: boolean? }?) -> Command,
		list: (path: string) -> Command,
		image: (path: string) -> Command,
		frontmatter: (path: string) -> Command,
		roots: () -> Command,
		remote: (path: string) -> Command,
		write: (path: string, text: string) -> Command,
		remove: (path: string) -> Command,
		rename: (from: string, to: string) -> Command,
		mkdir: (path: string) -> Command,
	},
	blobs: {
		put_file: (path: string) -> Command,
		save: (blob: { id: string, [string]: any }, path: string) -> Command,
	},
	time: {
		["local"]: (at: number) -> Command,
		format: (at: number) -> Command,
		parse: (text: string) -> Command,
		duration: (text: string) -> Command,
	},
	secrets: {
		has: (name: string) -> Command,
		forget: (name: string) -> Command,
	},
	http: {
		request: (request: HttpRequest) -> Command,
	},
	github: {
		request: (request: GithubRequest) -> Command,
		download_log: (request: GithubLogRequest) -> Command,
	},
	decide: {
		ask: (request: DecideRequest) -> Command,
	},
	transcript: () -> Command,
	measure: (rewrite: { [string]: any }) -> Command,
	archive: {
		path: (kind: string?) -> Command,
		write: (path: string, text: string) -> Command,
	},
	notice: (notice: { title: string, body: string? }) -> Command,
	chats: {
		steer: (chat: { run: string, text: string }) -> Command,
	},
	agents: {
		notify: (args: { text: string }) -> Command,
		ask: (args: { question: string, choices: { string }? }) -> Command,
		waiting: (args: {}) -> Command,
		peers: (args: {}) -> Command,
		create: (args: { name: string, purpose: string }) -> Command,
		repositories: (args: {}) -> Command,
		request_repository: (args: { repo: string }) -> Command,
		github: (args: { repo: string, kind: "issue" | "pull", number: number }) -> Command,
		pull: (args: { repo: string, issue: string, action: PullAction }) -> Command,
		change: (args: { issue: string, repository: string }) -> Command,
		report: (args: WorkReport) -> Command,
		change_status: (args: { issue: string }) -> Command,
		review_change: (args: { issue: string, receipt: string, decision: WorkDecision }) -> Command,
		send: (args: { to: string, text: string }) -> Command,
		handoff: (args: { to: string, key: string, brief: AgentBrief, app: string? }) -> Command,
		receipt: (args: { key: string }) -> Command,
		reply: (args: { request: AgentRequest, summary: string }) -> Command,
		app: (args: AppCommand) -> Command,
		program: (args: ProgramCommand) -> Command,
		workspace: (args: WorkspaceCommand) -> Command,
		schedule: (args: { plan: SchedulePlan }) -> Command,
		scheduled: (args: {}) -> Command,
		unschedule: (args: { name: string }) -> Command,
	},
	allow: (ask: { title: string, text: string? }) -> Command,
	ask: (form: { questions: { any } }) -> Command,
	answer: (answer: { call: string, answers: any?, declined: boolean? }) -> Command,
	interface: (action: string, args: { [string]: any }?) -> Command,
	tool: (name: string, args: { [string]: any }?) -> Command,
	infer: (request: InferRequest) -> Command,
}

-- What stands before a line in an app: an agent, an app, one of heiko's
-- icons or a number.
export type Face = { agent: string } | { app: string } | { icon: string } | { number: number }

export type Destination = "repositories" | "phones" | "plugins" | "models" | "issues" | "active_work"
	| { agent: string } | { app: string } | { session: string }

export type Lanes = {
	from: number,
	to: number,
	ticks: { { at: number, label: string } }?,
	rows: {
		{
			title: string,
			face: Face?,
			detail: string?,
			spans: { { from: number, to: number, label: string?, tone: Tone? } }?,
			share: number?,
		}
	},
	share: string?,
}

type HeikoUiReceipt = {
	count: (n: number, noun: string) -> ReceiptPart,
	stamp: (text: string, of: Tone?) -> ReceiptPart,
	measure: (text: string) -> ReceiptPart,
}

type HeikoUiForm = {
	code: (lang: string?, text: string, opts: { first_line: number? }?) -> StepForm,
	matches: (lines: { { path: string?, number: number?, text: string?, matched: boolean?, spans: { { number } }? } }) -> StepForm,
	names: (names: { string | { text: string?, tone: Tone?, [number]: string } }, noun: string?) -> StepForm,
	record: (pairs: { { key: string?, value: string?, [number]: string } }) -> StepForm,
	tree: (node: UiPiece, opts: { folds: boolean? }?) -> StepForm,
}

type HeikoUi = {
	text: (text: string) -> UiPiece,
	rich: (text: string) -> UiPiece,
	mono: (text: string) -> UiPiece,
	badge: (text: string, hot: boolean?) -> UiPiece,
	num: (text: string | number) -> UiPiece,
	rows: (rows: { { any } } | { [string]: any }) -> UiPiece,
	list: (items: { UiChild }) -> UiPiece,
	code: (lang: string?, text: string, opts: { first_line: number? }?) -> UiPiece,
	toned: (text: string, of: Tone?, mono: boolean?) -> UiPiece,
	stack: (children: { UiChild }) -> UiPiece,
	row: (children: { UiChild }) -> UiPiece,
	csv: (label: string, action: string, args: { [string]: any }?) -> UiPiece,
	button: (
		label: string,
		action: string,
		args: { [string]: any }?,
		kind: ButtonKind?,
		icon_or_opts: (string | { confirm: string?, icon: string?, size: ButtonSize?, wide: boolean? })?,
		size: ButtonSize?,
		wide: boolean?
	) -> UiPiece,
	gap: (size: GapSize?) -> UiPiece,
	switch: (label: string, detail: string?, on: boolean, action: string, args: { [string]: any }?) -> UiPiece,
	markdown: (text: string) -> UiPiece,
	prose: (markdown: string) -> UiPiece,
	progress: (value: number, opts: { label: string?, tone: Tone? }?) -> UiPiece,
	alert: (tone: Tone?, text: string, title: string?) -> UiPiece,
	metric: (label: string, value: string | number, opts: { delta: string?, tone: Tone? }?) -> UiPiece,
	details: (rows: { { label: string?, value: UiChild?, [number]: any } }) -> UiPiece,
	board: (columns: { { title: string, badge: (string | number)?, items: { UiChild }? } }) -> UiPiece,
	disclosure: (title: string, children: { UiChild }, open: boolean?) -> UiPiece,
	chart: (
		kind: ("bar" | "horizontal_bar" | "line" | "columns")?,
		series: { { label: string, value: number, tone: Tone? } },
		opts: { title: string?, unit: string? }?
	) -> UiPiece,
	timeline: (items: { { date: string, title: string, detail: string?, badge: string?, tone: Tone?, children: { UiChild }? } }) -> UiPiece,
	drawer: (trigger: string, title: string, children: { UiChild }, kind: ButtonKind?) -> UiPiece,
	pill: (text: string, mono: boolean?) -> UiPiece,
	heading: (text: string) -> UiPiece,
	title: (text: string, subtitle_or_opts: (string | { subtitle: string?, face: Face? })?) -> UiPiece,
	item: (title: string, opts: {
		face: Face?,
		detail: string?,
		note: string?,
		card: boolean?,
		record: (string | number)?,
		children: { UiChild }?,
	}?) -> UiPiece,
	tile: (
		label: string,
		text: string,
		action: string,
		args: { [string]: any }?,
		opts: { faces: { Face }?, notes: { { text: string, face: Face? } }? }?
	) -> UiPiece,
	lanes: (lanes: Lanes) -> UiPiece,
	open: (label: string, to: Destination, kind: ButtonKind?) -> UiPiece,
	header: (title: string, opts: { meta: (string | number | { UiChild })?, actions: { UiChild }? }?) -> UiPiece,
	bars: (lit: number, opts: { total: number?, look: BarsLook?, marks: { number }?, labels: { BarLabel }? }?) -> UiPiece,
	status: (of: State, count: number?, label: string?) -> UiPiece,
	step: (step: { tool: string?, kind: ToolKind?, subject: string?, receipt: string?, state: StepState?, icon: string? }) -> UiPiece,
	tool: (name: string) -> UiPiece,
	note: (note: Opens & { title: string, pill: string?, links: string?, age: string?, text: string?, action: string?, args: { [string]: any }? }) -> UiPiece,
	search: (id: string, opts: { placeholder: string?, submit: string?, focus: number? }?) -> UiPiece,
	table: (head: { string }, rows: { { UiChild } }, opts: { widths: { number }?, sortable: boolean?, searchable: boolean?, records: { string | number }? }?) -> UiPiece,
	section: (id: string, title: string, children: { UiChild }, opts: { open: boolean?, small: boolean?, lead: { UiChild }? }?) -> UiPiece,
	input: (id: string, opts: { placeholder: string?, initial: (string | number)?, multiline: boolean?, submit: string?, keep: boolean?, focus: number?, kind: ("text" | "number" | "date")?, prefix: string?, suffix: string? }?) -> UiPiece,
	date: (id: string, opts: { placeholder: string?, initial: string?, keep: boolean?, prefix: string?, suffix: string? }?) -> UiPiece,
	number: (id: string, opts: { placeholder: string?, initial: (string | number)?, keep: boolean?, prefix: string?, suffix: string? }?) -> UiPiece,
	secret: (name: string, opts: { placeholder: string? }?) -> UiPiece,
	card: (children: { UiChild }, opts: { record: string | number }?) -> UiPiece,
	ask: (text: string, answers: { UiChild }?, children: { UiChild }?) -> UiPiece,
	spacer: () -> UiPiece,
	diff: (text: string, path: string?) -> UiPiece,
	ago: (id: string, at: number) -> UiPiece,
	graph: (nodes: { { id: string, label: string?, x: number?, y: number?, tone: Tone?, focus: boolean?, page: string?, params: { [string]: any }? } }, edges: { { string } }, height: number?) -> UiPiece,
	dependency_layout: ({ string }, (string) -> { string }, (string) -> boolean) -> { nodes: { { id: string, label: string, x: number, y: number, tone: Tone, focus: boolean } }, edges: { { string } }, done: number, total: number },
	tabs: (id: string, tabs: { { badge: string?, hot: boolean?, [number]: any } }, opts: { before: { UiChild }? }?) -> UiPiece,
	rule: () -> UiPiece,
	empty: (text: string) -> UiPiece,
	link: (label: string, page: string, opts: { plugin: string?, params: { [string]: any }? }?) -> UiPiece,
	toggle: (key: string, label: string?) -> UiPiece,
	choice: (id: string, options: { string }, opts: { label: string?, initial: string?, multi: boolean?, style: ("pills" | "dropdown")?, keep: boolean? }?) -> UiPiece,
	select: (id: string, options: { string }, opts: { label: string?, initial: string?, multi: boolean?, keep: boolean? }?) -> UiPiece,
	field: (key: string, opts: { kind: ("text" | "number")?, placeholder: string? }?) -> UiPiece,
	status_line: (text: string, detail: string?) -> { text: string, detail: string? },
	map: (piece: UiPiece, lift: (action: string, args: { [string]: any }) -> (string, { [string]: any }?)) -> UiPiece,
	receipt: HeikoUiReceipt,
	form: HeikoUiForm,
}

-- What a sidebar entry shows (`owner_data().nav`, `app().nav`): a
-- count, drawn as a quiet number, never a mark that asks for attention.
export type NavData = {
	detail: string?,
}

-- The run's row in the sidebar, as a view's `row`.
export type RunRow = {
	line: string,
	count: string?,
	tone: ("good" | "warn" | "bad")?,
	icon: string?,
	phone_line: string?,
}

type HeikoMachine = {
	initial: { [string]: any },
	tag: string,
	strict: boolean,
	fields: { [string]: { [string]: "required" | "optional" } },
	on: { [string]: { [string]: (state: any, event: any) -> (any, { any }?) } },
	shape: (self: HeikoMachine, state: any) -> (boolean, string?),
	is: (self: HeikoMachine, state: any, tag: string) -> boolean,
	tags: (self: HeikoMachine) -> { string },
	events: (self: HeikoMachine) -> { string },
	handles: (self: HeikoMachine, state: any, event: string) -> boolean,
	step: (self: HeikoMachine, state: any, event: { event: string, [string]: any }) -> (any, { any }),
}

type HeikoMachineSpec = {
	states: { [string]: { string } },
	initial: { [string]: any },
	on: { [string]: { [string]: (state: any, event: any) -> (any, { any }?) } },
	effects: { string }?,
	strict: boolean?,
	tag: string?,
}

type Gen<T> = {
	map: <U>(self: Gen<T>, f: (T) -> U) -> any,
	flatmap: <U>(self: Gen<T>, f: (T) -> any) -> any,
	filter: (self: Gen<T>, keep: (T) -> boolean) -> Gen<T>,
}

type Draw = <T>(gen: Gen<T>) -> T

type HeikoTestGen = {
	integers: (opts: { min: number?, max: number? }?) -> Gen<number>,
	floats: (opts: { min: number?, max: number? }?) -> Gen<number>,
	booleans: (opts: { p: number? }?) -> Gen<boolean>,
	text: (opts: { min: number?, max: number?, codec: string?, alphabet: string?, min_codepoint: number?, max_codepoint: number?, categories: { string }?, exclude_categories: { string }?, include_characters: string?, exclude_characters: string? }?) -> Gen<string>,
	from_regex: (pattern: string, opts: { fullmatch: boolean? }?) -> Gen<string>,
	just: <T>(value: T) -> Gen<T>,
	sampled_from: <T>(values: { T }) -> Gen<T>,
	one_of: <T>(gens: { Gen<T> }) -> Gen<T>,
	optional: <T>(gen: Gen<T>) -> Gen<T?>,
	lists: <T>(element: Gen<T>, opts: { min: number?, max: number?, unique: boolean? }?) -> Gen<{ T }>,
	dicts: <K, V>(keys: Gen<K>, values: Gen<V>, opts: { min: number?, max: number? }?) -> Gen<{ [K]: V }>,
	records: (fields: { [string]: Gen<any> }) -> Gen<{ [string]: any }>,
	composite: <T>(build: (draw: Draw) -> T) -> Gen<T>,
}

type HeikoTestUi = {
	walk: (tree: any, visit: (node: UiPiece) -> ()) -> (),
	find: (tree: any, kind: string?, match: (string | (node: UiPiece) -> boolean)?) -> { UiPiece },
	texts: (tree: any) -> { string },
	has_text: (tree: any, needle: string) -> boolean,
}

export type ProbedElement = {
	id: string,
	kind: string,
	text: string,
	x: number,
	y: number,
	w: number,
	h: number,
}

export type ScreenApp = {
	screens: () -> { string },
	open: (self: ScreenApp, screen: string) -> (),
	render_tree: (self: ScreenApp, node: { [string]: any }) -> (),
	take_tree_actions: (self: ScreenApp) -> { { kind: string, [string]: any } },
	resize: (self: ScreenApp, width: number, height: number) -> (),
	desktop: (self: ScreenApp) -> (),
	phone: (self: ScreenApp) -> (),
	preview: (self: ScreenApp) -> (),
	click: (self: ScreenApp, selector: string) -> (),
	click_xy: (self: ScreenApp, x: number, y: number) -> (),
	reset: (self: ScreenApp) -> (),
	fresh: (self: ScreenApp) -> (),
	type: (self: ScreenApp, text: string) -> (),
	key: (self: ScreenApp, keystrokes: string) -> (),
	host_update: (self: ScreenApp, update: { [string]: any }) -> (),
	run_event: (self: ScreenApp, event: { [string]: any }) -> (),
	-- The phone's driver pairs with the address last typed, as the demo's computer.
	answer_pairing: (self: ScreenApp) -> (),
	seed_catalog: (self: ScreenApp, spec: { [string]: any }) -> (),
	seed_run: (self: ScreenApp, spec: { [string]: any }) -> (),
	agent_form: (self: ScreenApp, action: string, options: { [string]: any }?) -> any,
	external_package: (self: ScreenApp, action: string, options: { [string]: any }?) -> any,
	issue_form: (self: ScreenApp, action: string, options: { [string]: any }?) -> any,
	elements: (self: ScreenApp) -> { ProbedElement },
	route: (self: ScreenApp) -> string,
	events: (self: ScreenApp) -> { any },
	take_events: (self: ScreenApp) -> { any },
	take_clipboard: (self: ScreenApp) -> { string },
	take_documents: (self: ScreenApp) -> { string },
	take_open_urls: (self: ScreenApp) -> { string },
	take_desktop_actions: (self: ScreenApp) -> { { action: string, target: any } },
	resolve_file_dialog: (self: ScreenApp, path: string?) -> (),
	active_owner: (self: ScreenApp) -> string?,
	assert_visible: (self: ScreenApp, selector: string) -> (),
	assert_present: (self: ScreenApp, selector: string) -> (),
	assert_hittable: (self: ScreenApp, selector: string) -> (),
	scroll_into_view: (self: ScreenApp, selector: string) -> (),
	assert_inside: (self: ScreenApp, selector: string, container: string) -> (),
	assert_text: (self: ScreenApp, needle: string) -> (),
	assert_route: (self: ScreenApp, expected: string) -> (),
	assert_layout_clean: (self: ScreenApp) -> (),
}

type TestAgent = {
	state: { [string]: any },
	describe: (self: TestAgent) -> { triggers: { { name: string, kind: { [string]: any } } } },
	poll: (self: TestAgent, name: string, result: any) -> { { id: string, data: any } },
	notice: (self: TestAgent, name: string, result: any) -> string?,
}

type HeikoTest = {
	case: (name: string, check: () -> ()) -> (),
	fixture: (name: string, make: () -> any) -> (),
	loop: (name: string, spec: { [string]: any }, check: (run: any) -> ()) -> (),
	screen: (name: string, check: (app: ScreenApp) -> ()) -> (),
	screen_property: (
		name: string,
		check: (draw: Draw, app: ScreenApp) -> (),
		opts: { cases: number?, reproduce: string? }?
	) -> (),
	screen_machine: (
		name: string,
		spec: {
			init: (draw: Draw, app: ScreenApp) -> any,
			rules: { [string]: any },
			steps: number?,
			invariant: ((model: any) -> ())?,
		},
		opts: { cases: number?, reproduce: string? }?
	) -> (),
	png: (width: number, height: number) -> { png: { width: number, height: number } },
	bytes: (base64: string) -> { base64: string },
	equal: (got: any, want: any, what: string?) -> (),
	contains: (haystack: any, needle: string, what: string?) -> (),
	starts_with: (text: any, prefix: string, what: string?) -> (),
	ends_with: (text: any, suffix: string, what: string?) -> (),
	errors: (fn: () -> ...any, pattern: string?, what: string?) -> string,
	load: () -> { [string]: any },
	normalize_remote: (url: string) -> string?,
	run: (spec: { [string]: any }?) -> any,
	agent: (spec: { [string]: any }?) -> TestAgent,
	gen: HeikoTestGen,
	ui: HeikoTestUi,
	assume: (ok: boolean) -> (),
	note: (text: string) -> (),
	property: (name: string, check: (draw: Draw) -> (), opts: { cases: number?, reproduce: string? }?) -> (),
	machine: (name: string, spec: { [string]: any }, opts: { cases: number?, reproduce: string? }?) -> (),
	machine_of: (name: string, machine: HeikoMachine, spec: { [string]: any }?, opts: { cases: number?, reproduce: string? }?) -> (),
	hooks: (name: string, spec: { [string]: any }, opts: { cases: number?, reproduce: string? }?) -> (),
}

export type Heiko = {
	plugin: (spec: { [string]: any }) -> { [string]: any },
	agent: (spec: { [string]: any }) -> { [string]: any },
	secret: (name: string, prefix: string?) -> SecretRef,
	block: (reason: string) -> { decision: "block", reason: string },
	rewrite_args: (args: { [string]: any }) -> { decision: "rewrite", args: { [string]: any } },
	start: (plan: { context: { string }?, instructions: string?, effort: string?, input: string? }) -> { [string]: any },
	fail: (why: string) -> { fail: string },
	rewrite: (rewrite: { keep: { number }?, insert: { { before: number, text: string } }?, drops_conversation: boolean?, details: any?, drop_calls: { string }?, texts: { { index: number, text: string } }?, says: string?, body: UiPiece? }) -> { rewrite: { [string]: any } },
	result: (text: string, options: { flag: boolean?, details: any? }?) -> { text: string, flag: boolean, details: any? },
	effort: (level: string) -> { effort: string },
	continue: (message: string) -> { decision: "continue", message: string },
	reply: (text: string, data: any?) -> { heiko_reply: { text: string, data: any } },
	machine: (spec: HeikoMachineSpec) -> HeikoMachine,
	await: (command: Command) -> ...any,
	try: (command: Command) -> (boolean, ...any),
	all: (commands: { Command }) -> { AllReply },
	give: (command: Command) -> (),
	log: (text: any) -> (),
	cmd: HeikoCmd,
	ui: HeikoUi,
	text: HeikoText,
	schema: HeikoSchema,
	args: HeikoArgs,
	tests: HeikoTests,
	count: HeikoCount,
	values: HeikoValues,
	store: HeikoStore,
	search: HeikoSearch,
	records: {
		list: () -> never,
		page: () -> never,
		record: () -> never,
		transaction: (module: string) -> { __heiko_transaction_module: string },
	},
	files: HeikoFiles,
	http: HeikoHttp,
	github: HeikoGithub,
	time: HeikoTime,
	decide: HeikoDecide,
	compaction: HeikoCompaction,
	infer: (request: InferRequest) -> InferEnvelope,
	infer_all: (requests: { InferRequest }) -> { InferEnvelope },
	find_model: (
		models: { { id: string, family: string?, tier: string?, efforts: { string }?, [string]: any } }?,
		wanted: string?
	) -> { id: string, family: string?, tier: string?, efforts: { string }?, [string]: any }?,
	now: (env: HookEnv) -> number,
	now_ms: (env: HookEnv) -> number,
	test: HeikoTest,
}

declare json: {
	null: any,
	encode: (value: any) -> string,
	decode: (text: string) -> any,
}

declare toml: {
	encode: (value: { [string]: any }) -> string,
	decode: (text: string) -> { [string]: any },
}

declare yaml: {
	decode: (text: string) -> any,
}

declare regex: {
	is_match: (pattern: string, text: string) -> boolean,
	find: (pattern: string, text: string, start: number?) -> (string?, number?, number?),
	replace_all: (pattern: string, text: string, replacement: string) -> (string, number),
	replace_many: (patterns: { string }, text: string, replacement: string) -> (string, number),
}

declare base64: {
	encode: (bytes: string) -> string,
	decode: (text: string) -> string,
}

declare unicode: {
	lowercase: (text: string) -> string,
	words: (text: string) -> { string },
	is_alnum: (code: number) -> boolean,
	is_space: (code: number) -> boolean,
	debug_quote: (text: string) -> string,
	trim: (text: string) -> string,
	one_line: (text: string) -> string,
}

declare rfc3339: {
	format: (unix: number) -> string,
	parse: (text: string) -> number?,
	parse_duration: (text: string) -> number?,
	format_local: (unix: number, offset: number) -> string,
	parse_local: (text: string, offset: number) -> number?,
}

declare function array<T>(list: { T }?): { T }
