--!strict
-- The `heiko` module every Luau plugin and agent requires (ADR 0027,
-- ADR 0037): a plugin's or an agent's declaration, the answers a
-- plugin's hooks give, the view pieces, and what the host uses to read
-- them and call their hooks.

export type Tone = "neutral" | "good" | "warn" | "bad" | "info"
export type Accent = "orange" | "teal" | "yellow" | "cyan" | "blue" | "sky" | "purple" | "green"
export type ToolKind = "look" | "search" | "change" | "run" | "reach" | "people"
export type ButtonKind = "primary" | "plain" | "ghost"
export type ButtonSize = "small" | "medium" | "large"
export type GapSize = "small" | "medium" | "large"
export type FieldKind = "text" | "number" | "date"
export type ChoiceStyle = "pills" | "dropdown"
export type ChartKind = "bar" | "horizontal_bar" | "line" | "columns"
-- What stands before a line: an agent, an app, one of heiko's icons or a number.
export type Face = { agent: string } | { app: string } | { icon: string } | { number: number }
export type State = "working" | "done" | "met" | "stopped" | "ask" | "ready" | "flagged" | "held" | "goal" | "idle"
export type BarsLook = "calm" | "hot"
export type StepState = "done" | "running" | "failed" | "waits" | "stopped"

export type SecretRef = {
	["$secret"]: string,
	prefix: string?,
}

export type UiPiece = {
	piece: string,
	[string]: any,
}

export type UiChild = UiPiece | string

export type ReceiptPart = {
	part: string,
	[string]: any,
}

export type StepForm = {
	form: string,
	[string]: any,
}

export type Target = {
	plugin: any,
	page: string,
	params: { [string]: string },
}

export type BarLabel = {
	at: number,
	text: string,
}

type CodeOpts = { first_line: number? }
type HeaderOpts = { meta: any, actions: any }
type BarsOpts = { total: number?, look: BarsLook?, marks: { number }?, labels: { BarLabel }? }
type SearchOpts = { placeholder: string?, submit: string?, focus: number? }
type InputOpts = {
	placeholder: string?,
	initial: (string | number)?,
	multiline: boolean?,
	submit: string?,
	keep: boolean?,
	focus: number?,
	kind: FieldKind?,
	prefix: string?,
	suffix: string?,
}
type SecretOpts = { placeholder: string? }
type LinkOpts = { plugin: string?, params: { [any]: any }? }
type FieldOpts = { kind: ("text" | "number")?, placeholder: string? }
type TreeOpts = { folds: boolean? }
type ProgressOpts = { label: string?, tone: Tone? }
type MetricOpts = { delta: string?, tone: Tone? }
type ChoiceOpts = {
	label: string?,
	initial: string?,
	multi: boolean?,
	style: ChoiceStyle?,
	keep: boolean?,
}
type ChartOpts = { title: string?, unit: string? }
type ButtonOpts = { confirm: string?, icon: string?, size: ButtonSize?, wide: boolean? }
type TableOpts = { widths: { number }?, sortable: boolean?, searchable: boolean?, records: { any }? }

type CommandEntry = {
	name: string,
	description: string,
	args: string,
	icon: string,
	popover: any,
}

type JobEntry = {
	name: string,
	every: number,
	label: string,
}

type ToolEntry = {
	name: string,
	description: string,
	parameters: any,
	step: boolean,
	subject: string?,
	kind: ToolKind?,
	when: string?,
	audience: string?,
	exposure: string,
	whole: boolean?,
	output_schema: any?,
}

type GraphNodeEntry = {
	id: string,
	label: any,
	x: number,
	y: number,
	tone: Tone,
	focus: boolean,
	to: any,
}

type TabEntry = {
	label: string,
	badge: string?,
	hot: boolean?,
	children: { UiPiece },
}

type MatchLineEntry = {
	path: string,
	number: number,
	text: string,
	matched: boolean,
	spans: { { number } },
}

-- Host-injected sandbox globals and virtual module loader.
local host: { [string]: any } = _G
local array: (list: { any }?) -> any = host.array
local json: {
	null: any,
	encode: (value: any) -> string,
	decode: (text: string) -> any,
} = host.json
local load_module: (name: string) -> any = require :: any

local heiko: { [string]: any } = {}
local ui: { [string]: any } = {}
heiko.ui = ui

-- The host registers this marker as a bounded, read-only records query.
heiko.records = table.freeze({
	list = function(): never
		error("records.list is available through the client service port", 2)
	end,
	page = function(): never
		error("records.page is available through the client service port", 2)
	end,
	record = function(): never
		error("records.record is available through the client service port", 2)
	end,
	transaction = function(module: string): { __heiko_transaction_module: string }
		return (table.freeze({ __heiko_transaction_module = module }) :: any) :: { __heiko_transaction_module: string }
	end,
})

-- A plugin: its table, checked.
function heiko.plugin(spec: { [string]: any }): { [string]: any }
	if type(spec) ~= "table" then
		error("heiko.plugin takes a table", 2)
	end
	if spec.name ~= nil or spec.description ~= nil then
		error("a plugin's name and description are in its heiko.toml", 2)
	end
	-- Commands from what the plugin keeps of the app (ADR 0050, gap K):
	-- `list(app)` gives them by name, and `run(name, text, ctx)` carries
	-- one out, as the action `/name`.
	if type(spec.commands) == "table" and type(spec.commands.list) == "function" then
		local listed: { [string]: any } = spec.commands
		if type(listed.run) ~= "function" then
			error("listed commands need a `run`", 2)
		end
		local listed_run: (name: string, text: string, model: any, env: { [string]: any }) -> any = listed.run
		spec.listed = listed
		-- What the host lists of them, as `heiko._commands` reads a table.
		listed._list = function(input: any): { CommandEntry }
			return heiko._commands(listed.list(input))
		end
		spec.commands = nil
		local actions: { [string]: any } = spec.actions or {}
		spec.actions = setmetatable(actions, {
			__index = function(_: any, key: any): any
				if type(key) == "string" and string.sub(key, 1, 1) == "/" then
					return function(args: { [string]: any }, model: any, env: { [string]: any }): any
						env.drafts = args.drafts or {}
						return listed_run(string.sub(key, 2), args.text or "", model, env)
					end
				end
				return nil
			end,
		})
	end
	-- Each command runs as the action `/name`, given the text after it.
	for name, command in (spec.commands or {}) :: { [any]: any } do
		if type(command) ~= "table" or type(command.run) ~= "function" then
			error(`command \`{tostring(name)}\` needs a \`run\``, 2)
		end
		local run_command: (text: string, model: any, env: { [string]: any }) -> any = command.run
		spec.actions = spec.actions or {}
		spec.actions["/" .. tostring(name)] = function(args: { [string]: any }, model: any, env: { [string]: any }): any
			-- What the popover's inputs say, by id.
			env.drafts = args.drafts or {}
			return run_command(args.text or "", model, env)
		end
	end
	-- What `infer{ tools }` calls the plugin's own tools from.
	heiko._spec = spec
	return spec
end

-- An agent (ADR 0037): its table, checked. What wakes it is its
-- `triggers`, each by the name its events carry.
function heiko.agent(spec: { [string]: any }): { [string]: any }
	if type(spec) ~= "table" then
		error("heiko.agent takes a table", 2)
	end
	if spec.name ~= nil or spec.description ~= nil then
		error("set the name and purpose in Agent settings, outside agent.luau", 2)
	end
	if spec.triggers ~= nil and type(spec.triggers) ~= "table" then
		error("an agent's `triggers` is a table of triggers by name", 2)
	end
	return spec
end

-- A secret by name, from heiko's secret store: what an HTTP request's
-- headers or body may hold. The host puts the value in as the request
-- leaves; Luau never sees it. `"Bearer " .. heiko.secret("github")` is the
-- secret with that text before its value, as is
-- `heiko.secret("github", "Bearer ")`.
local Secret: { [string]: any } = {}

function heiko.secret(name: string, prefix: string?): SecretRef
	if type(name) ~= "string" or name == "" then
		error("heiko.secret takes a secret's name", 2)
	end
	if prefix ~= nil and type(prefix) ~= "string" then
		error("heiko.secret's prefix is text", 2)
	end
	return (setmetatable({ ["$secret"] = name, prefix = prefix }, Secret) :: any) :: SecretRef
end

Secret.__concat = function(left: any, right: any): SecretRef
	if type(left) == "string" and getmetatable(right) == Secret then
		return heiko.secret(right["$secret"], left .. (right.prefix or ""))
	end
	error('a secret can only follow text, as in "Bearer " .. heiko.secret("github")', 2)
end
table.freeze(Secret)

-- A plugin's commands as the host reads them: each by name, with what it
-- does and what follows it, in name order.
function heiko._commands(commands: { [string]: any }?): { CommandEntry }
	local list: { CommandEntry } = array({})
	for name, command in (commands or {}) :: { [string]: any } do
		table.insert(list, {
			name = name,
			description = command.description or "",
			args = command.args or "",
			icon = command.icon or "",
			popover = if command.popover
				then {
					decide = command.popover.decide,
					no_decide = command.popover.no_decide or command.popover.decide,
				}
				else json.null,
		})
	end
	table.sort(list, function(a: CommandEntry, b: CommandEntry): boolean
		return a.name < b.name
	end)
	return list
end

-- How many times a plugin's `before_stop` may keep a run going, as it
-- declares: a whole number from 1 to 20, or `json.null` for heiko's own.
function heiko._continues(continues: any): any
	if continues == nil then
		return json.null
	end
	if type(continues) ~= "number" or continues % 1 ~= 0 or continues < 1 or continues > 20 then
		error("`continues` is a whole number from 1 to 20", 0)
	end
	return continues
end

-- The names of a table's functions, in order.
function heiko._names(functions: { [string]: any }?): { string }
	local names: { string } = array({})
	for name in (functions or {}) :: { [string]: any } do
		table.insert(names, name)
	end
	table.sort(names)
	return names
end

-- A plugin's jobs as the host reads them: each by name, with how often
-- it runs and what it does, in name order.
function heiko._jobs(jobs: { [string]: any }?): { JobEntry }
	local list: { JobEntry } = array({})
	for name, job in (jobs or {}) :: { [string]: any } do
		if type(job) ~= "table" or type(job.run) ~= "function" then
			error(`job \`{tostring(name)}\` needs a \`run\``, 2)
		end
		table.insert(list, {
			name = name,
			every = job.every,
			label = if job.label == nil then name else job.label,
		})
	end
	table.sort(list, function(a: JobEntry, b: JobEntry): boolean
		return a.name < b.name
	end)
	return list
end

local FORGE_HOOKS: { string } = table.freeze({
	"account",
	"repos",
	"find_pull",
	"open_pull",
	"checks",
	"refused",
	"pull_status",
	"merge_pull",
	"fetch_issue",
})

-- A `forge` table as the host reads it: what it names, and which of its
-- hooks it has.
function heiko._forge(forge: { [string]: any }): { [string]: any }
	local hooks: { string } = array({})
	for _, name in FORGE_HOOKS do
		if type(forge[name]) == "function" then
			table.insert(hooks, name)
		end
	end
	return {
		name = forge.name or "",
		id = forge.id or "",
		host = forge.host or "",
		token = forge.token or "",
		hooks = hooks,
	}
end

-- What `before_tool` answers.
function heiko.block(reason: any): { decision: string, reason: string }
	return { decision = "block", reason = tostring(reason) }
end

-- What `before_tool` answers to rewrite the call's arguments before the
-- tool runs (re-validated against the tool's input schema).
function heiko.rewrite_args(args: { [string]: any }): { decision: string, args: { [string]: any } }
	if type(args) ~= "table" then
		error("rewrite_args expects a table of arguments", 0)
	end
	return { decision = "rewrite", args = args }
end

-- What `start` answers: `context`, texts the run's first message
-- starts with, `instructions`, added to the run's own, and `effort`, the
-- reasoning effort the run starts at when it is on auto.
function heiko.start(plan: { [string]: any }): { [string]: any }
	return {
		context = plan.context or array({}),
		instructions = plan.instructions or json.null,
		effort = plan.effort or json.null,
		input = plan.input or json.null,
	}
end

-- What `start` answers to end the run at once, with `why` as its error:
-- what the plugin needs to check the run is broken, and it says so
-- rather than let the run go on unchecked.
function heiko.fail(why: any): { fail: string }
	return { fail = tostring(why) }
end

-- What `rewrite_context` answers to rewrite the context: `keep`, the
-- messages to keep by their `index`; `insert`, texts to put `before` a
-- message; `drops_conversation`, whether it drops what was said.
function heiko.rewrite(rewrite: { [string]: any }): { rewrite: { [string]: any } }
	return {
		rewrite = {
			keep = rewrite.keep or array({}),
			insert = rewrite.insert or array({}),
			drops_conversation = rewrite.drops_conversation == true,
			details = rewrite.details or json.null,
			-- Calls dropped, by id, with their results; and messages
			-- whose text is replaced, each `{ index, text }`.
			drop_calls = rewrite.drop_calls or json.null,
			texts = rewrite.texts or json.null,
			-- What the run's row says it did, under the plugin's name,
			-- and an optional `heiko.ui` body the row opens onto.
			says = rewrite.says or json.null,
			body = rewrite.body or json.null,
		},
	}
end

-- What `after_tool_result` answers to have the model read `text` in
-- place of the call's result.
-- With `{ flag = false }` the call is not marked for the person's
-- review; with `{ details = value }` the tool result's structured
-- details are replaced with `value`.
function heiko.result(text: any, options: { flag: boolean?, details: any? }?): { text: string, flag: boolean, details: any? }
	local out: { text: string, flag: boolean, details: any? } = {
		text = tostring(text),
		flag = not (options ~= nil and options.flag == false),
	}
	if options ~= nil and options.details ~= nil then
		out.details = options.details
	end
	return out
end

-- What `before_request` answers to set the turn's reasoning effort:
-- "low", "medium", "high" and so on.
function heiko.effort(level: any): { effort: string }
	return { effort = tostring(level) }
end

-- What `before_stop` answers to go on.
function heiko.continue(message: any): { decision: string, message: string }
	return { decision = "continue", message = tostring(message) }
end

local pieces: (items: any) -> { UiPiece }, flag: (value: any, what: string) -> boolean = load_module("heiko_pure")(
	heiko,
	array,
	function(value: any): any
		return heiko.values.copy(value)
	end
)

-- The view pieces: plain tables a Rust renderer draws.
local TONES: { [string]: boolean } = table.freeze({
	neutral = true,
	good = true,
	warn = true,
	bad = true,
	info = true,
} :: { [string]: boolean })

local function tone(value: any): Tone
	if value == nil then
		return "neutral"
	end
	if type(value) ~= "string" or not TONES[value] then
		error(`a tone is neutral, good, warn, bad or info, not {tostring(value)}`, 3)
	end
	return value :: Tone
end

-- Prose with `code` and **bold**.
function ui.rich(text: any): UiPiece
	return { piece = "rich", text = tostring(text) }
end

function ui.mono(text: any): UiPiece
	return { piece = "mono", text = tostring(text) }
end

-- A number that is data: a count with its noun, a time, an id.
function ui.num(text: any): UiPiece
	return { piece = "num", text = tostring(text) }
end

-- Rows of a key and a value: a list of `{ key, value }`, or a table,
-- in its keys' order.
function ui.rows(rows: { [any]: any }): UiPiece
	local out: { { key: string, value: string } } = array({})
	if rows[1] ~= nil then
		for _, row in rows :: { { any } } do
			table.insert(out, { key = tostring(row[1]), value = tostring(row[2]) })
		end
	else
		local keys: { string } = {}
		for key in rows do
			table.insert(keys, tostring(key))
		end
		table.sort(keys)
		for _, key in keys do
			table.insert(out, { key = key, value = tostring(rows[key]) })
		end
	end
	return { piece = "rows", rows = out }
end

function ui.list(items: any): UiPiece
	return { piece = "list", items = pieces(items) }
end

-- Code, highlighted as `lang`; `opts.first_line` numbers its lines.
function ui.code(lang: any, text: any, opts: CodeOpts?): UiPiece
	local options: CodeOpts = opts or {}
	return {
		piece = "code",
		lang = if lang then tostring(lang) else nil,
		text = tostring(text),
		first_line = if options.first_line then math.floor(tonumber(options.first_line) or 1) else nil,
	}
end

-- A line in a tone: `good` for a passed test, `neutral` dims it.
-- `mono` sets it in the monospace face.
-- A big line, as a screen's headline, with a line under it.
function ui.toned(text: any, of: Tone?, mono: boolean?): UiPiece
	return { piece = "toned", text = tostring(text), tone = tone(of), mono = mono == true }
end

local BUTTONS: { [string]: boolean } = table.freeze({ primary = true, plain = true, ghost = true } :: { [string]: boolean })
local SIZES: { [string]: boolean } = table.freeze({ small = true, medium = true, large = true } :: { [string]: boolean })

-- A person can save a CSV snapshot from an agent-owned application.
function ui.csv(label: any, action: any, args: { [string]: any }?): UiPiece
    return { piece = "csv", label = tostring(label), action = tostring(action), args = args or {} }
end

-- A button that carries out the plugin's `actions[action]` with `args`;
-- `kind` is primary (the one thing to do), plain (the default) or ghost
-- (a word in a bar or a row). `icon`, one of heiko's icons by name, goes
-- before the label, or alone with an empty one. `size` is small (in a
-- row), medium (the default: in a bar or on a page) or large (on a
-- card; a finger's height on a phone). A `wide` one takes the whole
-- width.
function ui.button(
	label: any,
	action: any,
	args: { [string]: any }?,
	kind: ButtonKind?,
	icon_or_opts: (string | ButtonOpts)?,
	size: ButtonSize?,
	wide: boolean?
): UiPiece
	local button_kind: any = kind or "plain"
	if type(button_kind) ~= "string" or not BUTTONS[button_kind] then
		error(`a button's kind is primary, plain or ghost, not {tostring(button_kind)}`, 2)
	end
	local icon: string? = nil
	local confirm: string? = nil
	local button_size: ButtonSize? = size
	local button_wide: boolean? = wide
	if type(icon_or_opts) == "table" then
		local opts = icon_or_opts :: ButtonOpts
		if opts.icon ~= nil then
			icon = tostring(opts.icon)
		end
		if opts.confirm ~= nil then
			confirm = tostring(opts.confirm)
		end
		if opts.size ~= nil then
			button_size = opts.size
		end
		if opts.wide ~= nil then
			button_wide = opts.wide
		end
	elseif icon_or_opts ~= nil then
		icon = tostring(icon_or_opts)
	end
	if button_size ~= nil and (type(button_size) ~= "string" or not SIZES[button_size]) then
		error(`a button's size is small, medium or large, not {tostring(button_size)}`, 2)
	end
	return {
		piece = "button",
		label = tostring(label),
		action = tostring(action),
		args = args or {},
		kind = button_kind,
		icon = icon,
		size = button_size,
		wide = if button_wide == true then true else nil,
		confirm = confirm,
	}
end

local GAPS: { [string]: boolean } = table.freeze({ small = true, medium = true, large = true } :: { [string]: boolean })

-- Room between two pieces one under the other: small, medium (the
-- default) or large. A header after other pieces has room over it
-- already.
function ui.gap(size: GapSize?): UiPiece
	local gap_size: any = size or "medium"
	if type(gap_size) ~= "string" or not GAPS[gap_size] then
		error(`a gap is small, medium or large, not {tostring(gap_size)}`, 2)
	end
	return { piece = "gap", size = gap_size }
end

-- A switch that shows `on`, and carries out the plugin's
-- `actions[action]` with `args` when flipped (ADR 0050, gap L);
-- `detail` is a line under its label.
function ui.switch(label: any, detail: any, on: boolean?, action: any, args: { [string]: any }?): UiPiece
	return {
		piece = "switch",
		label = tostring(label),
		detail = if detail then tostring(detail) else nil,
		on = on == true,
		action = tostring(action),
		args = args or {},
	}
end

-- Markdown, drawn as a model's reply is.
function ui.markdown(text: any): UiPiece
	return { piece = "markdown", text = tostring(text) }
end

-- Markdown prose, accepted by both agent apps and plugin views.
function ui.prose(markdown: any): UiPiece
	return { piece = "prose", markdown = tostring(markdown) }
end

-- A progress bar from 0 to 100, with optional `label` and `tone`.
function ui.progress(value: any, opts: ProgressOpts?): UiPiece
	local options: ProgressOpts = opts or {}
	return {
		piece = "progress",
		value = math.max(0, math.min(100, math.floor(tonumber(value) or 0))),
		label = if options.label ~= nil then tostring(options.label) else nil,
		tone = if options.tone ~= nil then tone(options.tone) else nil,
	}
end

-- A toned callout with `text` and an optional `title`.
function ui.alert(of: Tone?, text: any, title: any?): UiPiece
	return {
		piece = "alert",
		tone = tone(of),
		text = tostring(text),
		title = if title ~= nil then tostring(title) else nil,
	}
end

-- A KPI metric card with `label`, `value`, optional `delta` and `tone`.
function ui.metric(label: any, value: any, opts: MetricOpts?): UiPiece
	local options: MetricOpts = opts or {}
	return {
		piece = "metric",
		label = tostring(label),
		value = tostring(value),
		delta = if options.delta ~= nil then tostring(options.delta) else nil,
		tone = if options.tone ~= nil then tone(options.tone) else nil,
	}
end

-- Key-value detail rows where `value` may be a `UiPiece` or string shorthand.
function ui.details(rows: { { [any]: any } }?): UiPiece
	local out: { { label: string, value: UiPiece } } = array({})
	for _, row in (rows or {}) :: { { [any]: any } } do
		local label = row.label
		if label == nil then
			label = row[1]
		end
		local value = row.value
		if value == nil then
			value = row[2]
		end
		local piece: UiPiece = if type(value) == "table" and type(value.piece) == "string"
			then value :: UiPiece
			else { piece = "text", text = tostring(if value == nil then "" else value) }
		table.insert(out, {
			label = tostring(label),
			value = piece,
		})
	end
	return { piece = "details", rows = out }
end

-- Multi-column board where each column has `title`, optional `badge`, and `items`.
function ui.board(columns: { { [string]: any } }?): UiPiece
	local out: { { title: string, badge: string?, items: { UiPiece } } } = array({})
	for _, col in (columns or {}) :: { { [string]: any } } do
		table.insert(out, {
			title = tostring(col.title),
			badge = if col.badge ~= nil then tostring(col.badge) else nil,
			items = pieces(col.items or {}),
		})
	end
	return { piece = "board", columns = out }
end

-- A collapsible disclosure section with `title`, `children`, and optional `open`.
function ui.disclosure(title: any, children: any, open: boolean?): UiPiece
	return {
		piece = "disclosure",
		title = tostring(title),
		open = open == true,
		children = pieces(children or {}),
	}
end

local CHART_KINDS: { [string]: boolean } = table.freeze({
	bar = true,
	horizontal_bar = true,
	line = true,
	columns = true,
} :: { [string]: boolean })

-- A chart (`bar`, `horizontal_bar`, `line`, or `columns`) with `series` points and optional `title`/`unit`.
function ui.chart(kind: ChartKind?, series: { { [string]: any } }?, opts: ChartOpts?): UiPiece
	local chart_kind: any = kind or "bar"
	if type(chart_kind) ~= "string" or not CHART_KINDS[chart_kind] then
		error(`a chart's kind is bar, horizontal_bar, line or columns, not {tostring(chart_kind)}`, 2)
	end
	local out: { { label: string, value: number, tone: Tone? } } = array({})
	for _, point in (series or {}) :: { { [string]: any } } do
		table.insert(out, {
			label = tostring(point.label),
			value = tonumber(point.value) or 0,
			tone = if point.tone ~= nil then tone(point.tone) else nil,
		})
	end
	local options: ChartOpts = opts or {}
	return {
		piece = "chart",
		kind = chart_kind,
		title = if options.title ~= nil then tostring(options.title) else nil,
		unit = if options.unit ~= nil then tostring(options.unit) else nil,
		series = out,
	}
end

-- Chronological timeline entries with `date`, `title`, optional `detail`, `badge`, `tone`, and `children`.
function ui.timeline(items: { { [string]: any } }?): UiPiece
	local out: { { date: string, title: string, detail: string?, badge: string?, tone: Tone?, record: string?, children: { UiPiece }? } } =
		array({})
	for _, item in (items or {}) :: { { [string]: any } } do
		table.insert(out, {
			date = tostring(item.date),
			title = tostring(item.title),
			detail = if item.detail ~= nil then tostring(item.detail) else nil,
			badge = if item.badge ~= nil then tostring(item.badge) else nil,
			tone = if item.tone ~= nil then tone(item.tone) else nil,
			record = if item.record ~= nil then tostring(item.record) else nil,
			children = if item.children ~= nil then pieces(item.children) else nil,
		})
	end
	return { piece = "timeline", items = out }
end

-- A drawer triggered by a button (`trigger`) that opens a titled sheet with `children`.
function ui.drawer(trigger: any, title: any, children: any, kind: ButtonKind?): UiPiece
	local drawer_kind: any = kind or "plain"
	if type(drawer_kind) ~= "string" or not BUTTONS[drawer_kind] then
		error(`a drawer's kind is primary, plain or ghost, not {tostring(drawer_kind)}`, 2)
	end
	return {
		piece = "drawer",
		trigger = tostring(trigger),
		title = tostring(title),
		kind = drawer_kind,
		children = pieces(children or {}),
	}
end

-- A word in an outline: a kind, a column; `mono` for a code, such as a
-- priority.
function ui.pill(text: any, mono: boolean?): UiPiece
	return { piece = "pill", text = tostring(text), mono = flag(mono, "a pill's mono") }
end

-- A small quiet label over a group.
function ui.heading(text: any): UiPiece
	return { piece = "heading", text = tostring(text) }
end

-- A title on a page that has no bar of its own, with what it is about
-- under it: `(text, subtitle?)` or `(text, { subtitle? })`.
-- In an app, `face` stands before it.
function ui.title(text: any, subtitle: (string | { subtitle: string?, face: Face? })?): UiPiece
	local sub: any = subtitle
	local face: Face? = nil
	if type(sub) == "table" then
		face = sub.face
		sub = sub.subtitle
	end
	return {
		piece = "title",
		text = tostring(text),
		subtitle = if sub then tostring(sub) else json.null,
		face = face,
	}
end

-- Where a click goes: `opts.page` of this plugin, or of `opts.plugin`,
-- with `opts.params`; nothing without a page.
local function target(opts: { [string]: any }?): Target?
	if opts == nil or opts.page == nil then
		return nil
	end
	local params: { [string]: string } = {}
	for key, value in (opts.params or {}) :: { [any]: any } do
		params[tostring(key)] = tostring(value)
	end
	return {
		plugin = if opts.plugin then tostring(opts.plugin) else json.null,
		page = tostring(opts.page),
		params = params,
	}
end

-- A page's head. First in a page's view it is the top bar's content:
-- `title` is the last crumb, `opts.meta` (pieces: `ui.num`, a
-- `ui.status` with its total; a string or a number is one `ui.num`)
-- sits at the bar's right and
-- `opts.actions`, such as buttons, after it. Anywhere else it is a
-- section's title with them at its right.
function ui.header(title: any, opts: HeaderOpts?): UiPiece
	local options: HeaderOpts = opts or { meta = nil, actions = nil }
	local meta: any = options.meta
	if type(meta) == "string" or type(meta) == "number" then
		meta = { ui.num(meta) }
	end
	return {
		piece = "header",
		title = tostring(title),
		meta = pieces(meta),
		actions = pieces(options.actions),
	}
end

local function places(list: { any }?): { number }
	local out: { number } = array({})
	for _, at in (list or {}) :: { any } do
		table.insert(out, math.max(0, math.floor(tonumber(at) or 0)))
	end
	return out
end

local function bar_labels(labels: { { at: any, text: any } }?): { BarLabel }
	local under: { BarLabel } = array({})
	for _, label in (labels or {}) :: { { at: any, text: any } } do
		table.insert(under, { at = math.max(0, math.floor(tonumber(label.at) or 0)), text = tostring(label.text) })
	end
	return under
end

local LOOKS: { [string]: boolean } = table.freeze({ calm = true, hot = true } :: { [string]: boolean })

-- A measure as a row of bars, the first `lit` of them lit.
-- `opts.total` is how many there are (20 when not given); `opts.look`
-- is calm (the default: it only informs) or hot (it warns);
-- `opts.marks` are the places, from 0, of bars drawn in the text's
-- color, as thresholds on the row; `opts.labels` are `{ at = place,
-- text = text }`: small print under the row, each from the bar at its
-- place.
function ui.bars(lit: any, opts: BarsOpts?): UiPiece
	local options: BarsOpts = opts or {}
	local look: any = options.look or "calm"
	if type(look) ~= "string" or not LOOKS[look] then
		error(`bars are calm or hot, not {tostring(look)}`, 2)
	end
	local total = math.max(1, math.floor(tonumber(options.total) or 20))
	local labels = bar_labels(options.labels)
	return {
		piece = "bars",
		lit = math.max(0, math.min(total, math.floor(tonumber(lit) or 0))),
		total = total,
		look = if look ~= "calm" then look else nil,
		marks = places(options.marks),
		labels = if #labels > 0 then labels else nil,
	}
end

local STATES: { [string]: boolean } = table.freeze({
	working = true,
	done = true,
	met = true,
	stopped = true,
	ask = true,
	ready = true,
	flagged = true,
	held = true,
	goal = true,
	idle = true,
} :: { [string]: boolean })

local STATE_NAMES = "working, done, met, stopped, ask, ready, flagged, held, goal or idle"

local function state(value: any, what: string): State
	if type(value) ~= "string" or not STATES[value] then
		error(`{what} is {STATE_NAMES}, not {tostring(value)}`, 3)
	end
	return value :: State
end

local function count_or_null(count: any): any
	return if count ~= nil then math.max(0, math.floor(tonumber(count) or 0)) else json.null
end

-- A state, as its icon: working, done, met, stopped, ask, ready,
-- flagged, held, goal or idle. With a `count`, the count is beside it:
-- how many things are in that state. `label` names it for who cannot
-- see the icon. A state is never a word.
function ui.status(of: State, count: number?, label: string?): UiPiece
	return {
		piece = "status",
		state = state(of, "a status"),
		count = count_or_null(count),
		label = if label ~= nil then tostring(label) else json.null,
	}
end

-- What a tool does (ADR 0060), as its table's `kind` and a step say it.
local KINDS: { [string]: boolean } = table.freeze({
	look = true,
	search = true,
	change = true,
	run = true,
	reach = true,
	people = true,
} :: { [string]: boolean })

local STEP_STATES: { [string]: boolean } = table.freeze({
	done = true,
	running = true,
	failed = true,
	waits = true,
	stopped = true,
} :: { [string]: boolean })

-- A call made inside another (ADR 0060), as a row of the feed.
-- `step` holds its `tool`, and may hold its `kind` (look, search,
-- change, run, reach or people), its `subject` (a path, a command), its
-- `receipt` (`29 lines`), its `state`: done (the default), running,
-- failed, waits or stopped, and the `icon` a done step shows in place
-- of its kind's, one of the interface's line icons by name (`goal`).
function ui.step(step: { [string]: any }): UiPiece
	local step_state: any = step.state or "done"
	if type(step_state) ~= "string" or not STEP_STATES[step_state] then
		error(`a step is done, running, failed, waits or stopped, not {tostring(step_state)}`, 2)
	end
	if step.kind ~= nil and (type(step.kind) ~= "string" or not KINDS[step.kind]) then
		error(`a step's kind is look, search, change, run, reach or people, not {tostring(step.kind)}`, 2)
	end
	return {
		piece = "step",
		tool = tostring(step.tool or ""),
		kind = step.kind,
		subject = tostring(step.subject or ""),
		receipt = tostring(step.receipt or ""),
		state = step_state,
		icon = if step.icon ~= nil then tostring(step.icon) else nil,
	}
end

-- A tool's name in an outline.
function ui.tool(name: any): UiPiece
	return { piece = "tool", name = tostring(name) }
end

-- A note as its row. `note` holds its `title`, and may hold its kind
-- (`pill`), how many notes link it (`links`: `2 links`), how old it is
-- (`age`: `3 days ago`) and its first line (`text`). A click opens
-- `note.page` (of this plugin, or of `note.plugin`, with
-- `note.params`), or carries out `note.action` with `note.args`.
function ui.note(note: { [string]: any }): UiPiece
	local function maybe(value: any): any
		return if value ~= nil then tostring(value) else json.null
	end
	return {
		piece = "note",
		title = tostring(note.title or ""),
		pill = maybe(note.pill),
		links = maybe(note.links),
		age = maybe(note.age),
		text = tostring(note.text or ""),
		to = target(note),
		action = if note.action then tostring(note.action) else nil,
		args = if note.action then (note.args or {}) else nil,
	}
end

-- The field a list is searched with. `id` names it, and heiko keeps
-- what is typed in it. `opts.placeholder`, and `opts.submit`: the
-- action Enter carries out, with `{ text = draft }`; the draft stays.
function ui.search(id: any, opts: SearchOpts?): UiPiece
	local options: SearchOpts = opts or {}
	return {
		piece = "search",
		id = tostring(id),
		placeholder = if options.placeholder then tostring(options.placeholder) else json.null,
		submit = if options.submit then tostring(options.submit) else json.null,
		focus = if options.focus then math.floor(tonumber(options.focus) or 0) else json.null,
	}
end

-- A header over rows; each row is a list of pieces or strings.
-- `opts.widths` are the columns' shares of the width, 1 each when not
-- given. `opts.sortable` and `opts.searchable` enable interactive sorting
-- and filtering in agent apps. `opts.records` is the record of each row
-- in an agent app, as `ui.card` has one.
function ui.table(head: { any }?, rows: { { any } }?, opts: TableOpts?): UiPiece
	local h: { string } = array({})
	for _, cell in (head or {}) :: { any } do
		table.insert(h, tostring(cell))
	end
	local out: { { UiPiece } } = array({})
	for _, row in (rows or {}) :: { { any } } do
		table.insert(out, pieces(row))
	end
	local widths: { number }? = nil
	if opts ~= nil and opts.widths ~= nil then
		local list: { number } = array({})
		for _, width in opts.widths do
			table.insert(list, tonumber(width) or 1)
		end
		widths = list
	end
	local records: { string }? = nil
	if opts ~= nil and opts.records ~= nil then
		local list: { string } = array({})
		for _, record in opts.records do
			table.insert(list, tostring(record))
		end
		records = list
	end
	return {
		piece = "table",
		head = h,
		rows = out,
		widths = widths,
		sortable = if opts ~= nil and opts.sortable == true then true else nil,
		searchable = if opts ~= nil and opts.searchable == true then true else nil,
		records = records,
	}
end

-- A heading that opens and closes `children`. `id` names it among the
-- plugin's sections, so where the person left it is kept; `opts.open`
-- says whether it starts open, and `opts.small` makes it a line inside a
-- note rather than a page's heading.
function ui.section(
	id: any,
	title: any,
	children: any,
	opts: { open: boolean?, small: boolean?, lead: any }?
): UiPiece
	return {
		piece = "section",
		id = tostring(id),
		title = tostring(title),
		open = (opts ~= nil and opts.open) == true,
		small = (opts ~= nil and opts.small) == true,
		lead = pieces(if opts ~= nil then (opts.lead or {}) else {}),
		children = pieces(children),
	}
end

local FIELD_KINDS: { [string]: boolean } = table.freeze({
	text = true,
	number = true,
	date = true,
} :: { [string]: boolean })

-- A text input. `id` names it, and heiko keeps what is typed in it, the
-- draft, on every device and across restarts. `opts.placeholder`,
-- `opts.multiline`, `opts.kind` (`text`, `number`, `date`), `opts.prefix`,
-- `opts.suffix`, and `opts.submit`: the action Enter carries out,
-- with `{ text = draft }`.
function ui.input(id: any, opts: InputOpts?): UiPiece
	local options: InputOpts = opts or {}
	local kind: any = options.kind
	if kind ~= nil and (type(kind) ~= "string" or not FIELD_KINDS[kind]) then
		error(`an input's kind is text, number or date, not {tostring(kind)}`, 2)
	end
	return {
		piece = "input",
		id = tostring(id),
		placeholder = if options.placeholder then tostring(options.placeholder) else json.null,
		initial = if options.initial ~= nil then tostring(options.initial) else nil,
		multiline = options.multiline == true,
		submit = if options.submit then tostring(options.submit) else nil,
		keep = options.keep == true,
		-- A new number gives it the keys, once.
		focus = if options.focus then math.floor(tonumber(options.focus) or 0) else nil,
		kind = kind,
		prefix = if options.prefix ~= nil then tostring(options.prefix) else nil,
		suffix = if options.suffix ~= nil then tostring(options.suffix) else nil,
	}
end

-- A date input (`kind = "date"`).
function ui.date(id: any, opts: InputOpts?): UiPiece
	local merged: InputOpts = if opts ~= nil then table.clone(opts) else {}
	merged.kind = "date"
	return ui.input(id, merged)
end

-- A numeric input (`kind = "number"`).
function ui.number(id: any, opts: InputOpts?): UiPiece
	local merged: InputOpts = if opts ~= nil then table.clone(opts) else {}
	merged.kind = "number"
	return ui.input(id, merged)
end

-- An input for the secret `name`, one `uses.secrets` declares, on a page
-- of the app (ADR 0050, gap H): what is typed goes to heiko's secret store
-- on Enter, never to the plugin.
function ui.secret(name: any, opts: SecretOpts?): UiPiece
	local options: SecretOpts = opts or {}
	return {
		piece = "secret",
		name = tostring(name),
		placeholder = if options.placeholder then tostring(options.placeholder) else json.null,
	}
end

-- Pieces in a group of their own, under a hairline. In an agent app
-- `opts.record` is a short stable key of the record the card is about. It
-- leads the person between the record and the step that changed it.
function ui.card(children: any, opts: { record: any }?): UiPiece
	return {
		piece = "card",
		children = pieces(children),
		record = if opts ~= nil and opts.record ~= nil then tostring(opts.record) else nil,
	}
end

-- A question that waits on the person (`.ask`), under the call that
-- asks it: `text` in the body face, then its `answers` (large buttons,
-- the one to lead with primary) side by side, one under the other and
-- each the whole width on a phone, then the rest of its `children`.
function ui.ask(text: any, answers: any, children: any): UiPiece
	return {
		piece = "ask",
		text = tostring(text),
		answers = pieces(answers or {}),
		children = pieces(children or {}),
	}
end

-- Room that pushes what follows in a row to its end.
function ui.spacer(): UiPiece
	return { piece = "spacer" }
end

-- A unified diff, its lines numbered, colored as `path`'s language when
-- given.
function ui.diff(text: any, path: string?): UiPiece
	return { piece = "diff", text = tostring(text), path = if path then tostring(path) else json.null }
end

-- The time elapsed since `at`, in milliseconds since 1970 (`ctx.now.unix *
-- 1000` from a hook): `5m ago`, updating live. `id` names it.
function ui.ago(id: any, at: any): UiPiece
	return { piece = "ago", id = tostring(id), at = math.floor(tonumber(at) or 0) }
end

-- A small map: `nodes` are `{ id, label, x, y, tone, focus, page }`, with
-- `x` and `y` from 0 to 1 and `page` one of this plugin's pages to open;
-- `edges` are `{ from_id, to_id }`. `height` is in rems (12.5 by default).
function ui.graph(nodes: { { [string]: any } }?, edges: { { any } }?, height: number?): UiPiece
	local out: { GraphNodeEntry } = array({})
	for _, node in (nodes or {}) :: { { [string]: any } } do
		table.insert(out, {
			id = tostring(node.id),
			label = if node.label then tostring(node.label) else json.null,
			x = tonumber(node.x) or 0.5,
			y = tonumber(node.y) or 0.5,
			tone = tone(node.tone),
			focus = node.focus == true,
			to = if node.page
				then { plugin = json.null, page = tostring(node.page), params = node.params or {} }
				else json.null,
		})
	end
	local lines: { { string } } = array({})
	for _, edge in (edges or {}) :: { { any } } do
		table.insert(lines, { tostring(edge[1]), tostring(edge[2]) })
	end
	return { piece = "graph", nodes = out, edges = lines, height = tonumber(height) or 12.5 }
end

-- Tabs, one shown at a time: a list of `{ label, { pieces } }`. A tab
-- may have `badge`, a count after its label, and `hot` when the count
-- needs the person. `id` names them, so the tab the person chose is
-- kept. `opts.before`, pieces that share the tabs' row at its left,
-- such as the search of the list the tabs filter.
function ui.tabs(id: any, tabs: { { [any]: any } }?, opts: { before: any }?): UiPiece
	local out: { TabEntry } = array({})
	for _, tab in (tabs or {}) :: { { [any]: any } } do
		table.insert(out, {
			label = tostring(tab[1]),
			badge = if tab.badge ~= nil then tostring(tab.badge) else nil,
			hot = if flag(tab.hot, "a tab's hot") then true else nil,
			children = pieces(tab[2]),
		})
	end
	local before = pieces(if opts ~= nil then opts.before else nil)
	return { piece = "tabs", id = tostring(id), tabs = out, before = if #before > 0 then before else nil }
end

function ui.rule(): UiPiece
	return { piece = "rule" }
end

-- What shows where there is nothing yet.
function ui.empty(text: any): UiPiece
	return { piece = "empty", text = tostring(text) }
end

-- Text that opens `page` of this plugin, or of `opts.plugin`, with
-- `opts.params`.
function ui.link(label: any, page: any, opts: LinkOpts?): UiPiece
	local options: LinkOpts = opts or {}
	local params: { [string]: string } = {}
	for key, value in (options.params or {}) :: { [any]: any } do
		params[tostring(key)] = tostring(value)
	end
	return {
		piece = "link",
		label = tostring(label),
		to = {
			plugin = if options.plugin then tostring(options.plugin) else json.null,
			page = tostring(page),
			params = params,
		},
	}
end

-- Pieces bound to a key of the plugin's settings, for its settings page:
-- changing one saves that key, once the schema accepts the value.
-- A dotted key reaches into tables: `limits.max`.

function ui.toggle(key: any, label: string?): UiPiece
	return { piece = "toggle", key = tostring(key), label = if label then tostring(label) else json.null }
end

local CHOICE_STYLES: { [string]: boolean } = table.freeze({
	pills = true,
	dropdown = true,
} :: { [string]: boolean })

-- One of `options`, or several with `{ multi = true }`.
-- Works for both agent app forms (`id`, `label`, `initial`, `multi`, `style`, `keep`)
-- and plugin settings pages (`key`/`id`, `options`, `multi`).
function ui.choice(id: any, options: { any }?, opts: ChoiceOpts?): UiPiece
	local out: { string } = array({})
	for _, option in (options or {}) :: { any } do
		table.insert(out, tostring(option))
	end
	local o: ChoiceOpts = opts or {}
	local style: any = o.style
	if style ~= nil and (type(style) ~= "string" or not CHOICE_STYLES[style]) then
		error(`a choice's style is pills or dropdown, not {tostring(style)}`, 2)
	end
	return {
		piece = "choice",
		id = tostring(id),
		label = if o.label ~= nil then tostring(o.label) else nil,
		options = out,
		initial = if o.initial ~= nil then tostring(o.initial) else nil,
		multi = o.multi == true,
		style = style,
		keep = if o.keep == true then true else nil,
	}
end

-- Dropdown choice (`style = "dropdown"`).
function ui.select(id: any, options: { any }?, opts: ChoiceOpts?): UiPiece
	local merged: ChoiceOpts = if opts ~= nil then table.clone(opts) else {}
	merged.style = "dropdown"
	return ui.choice(id, options, merged)
end

-- A line of text, or a number with `{ kind = "number" }`.
function ui.field(key: any, opts: FieldOpts?): UiPiece
	local options: FieldOpts = opts or {}
	local kind: any = options.kind or "text"
	if kind ~= "text" and kind ~= "number" then
		error(`a field's kind is text or number, not {tostring(kind)}`, 2)
	end
	return {
		piece = "field",
		key = tostring(key),
		kind = kind,
		placeholder = if options.placeholder then tostring(options.placeholder) else json.null,
	}
end

-- The run's line in the list of plugins, for `view.status`: a short
-- text and a detail. These are words about data; a state is
-- `ui.status`.
function ui.status_line(text: any, detail: string?): { text: string, detail: any }
	return { text = tostring(text), detail = if detail then tostring(detail) else json.null }
end

-- A tool call's step (ADR 0064): what a tool's `step` gives, and what
-- `view.calls[call]` lays over it. Its receipt is a list of parts, from
-- `ui.receipt`; its body one form, from `ui.form`.
local receipt: { [string]: any } = {}
local form: { [string]: any } = {}
ui.receipt = receipt
ui.form = form

local function count_of(n: any): number
	return math.max(0, math.floor(tonumber(n) or 0))
end

-- `29 lines`: `noun` in the singular; heiko writes the plural.
function receipt.count(n: any, noun: any): ReceiptPart
	return { part = "count", n = count_of(n), noun = tostring(noun) }
end

-- `exit 100`, `worked`: a word or two in the tone `of`.
function receipt.stamp(text: any, of: Tone?): ReceiptPart
	return { part = "stamp", text = tostring(text), tone = tone(of) }
end

-- What is not a count: `4.0 KB of 18 KB`.
function receipt.measure(text: any): ReceiptPart
	return { part = "measure", text = tostring(text) }
end

-- Code, its lines numbered from `opts.first_line`, highlighted as `lang`.
function form.code(lang: any, text: any, opts: CodeOpts?): StepForm
	local options: CodeOpts = opts or {}
	return {
		form = "code",
		lang = if lang then tostring(lang) else json.null,
		text = tostring(text),
		first_line = if options.first_line then math.floor(tonumber(options.first_line) or 1) else json.null,
	}
end

-- Lines a search found: each `{ path, number, text, matched, spans }`.
function form.matches(lines: { { [string]: any } }?): StepForm
	local out: { MatchLineEntry } = array({})
	for _, line in (lines or {}) :: { { [string]: any } } do
		local spans: { { number } } = array({})
		for _, span in (line.spans or {}) :: { { any } } do
			table.insert(spans, array({ count_of(span[1]), count_of(span[2]) }))
		end
		table.insert(out, {
			path = tostring(line.path or ""),
			number = count_of(line.number),
			text = tostring(line.text or ""),
			matched = line.matched == true,
			spans = spans,
		})
	end
	return { form = "matches", lines = out }
end

-- Names in columns, each a string or `{ text, tone }`; `noun` is what
-- one is, for `+ N more`.
function form.names(names: { any }?, noun: string?): StepForm
	local out: { { text: string, tone: any } } = array({})
	for _, name in (names or {}) :: { any } do
		if type(name) == "table" then
			table.insert(out, {
				text = tostring(name.text or name[1]),
				tone = if name.tone then tone(name.tone) else json.null,
			})
		else
			table.insert(out, { text = tostring(name), tone = json.null })
		end
	end
	return { form = "names", names = out, noun = tostring(noun or "name") }
end

-- Keys and their values, in order: each `{ key, value }`.
function form.record(pairs_: { { [any]: any } }?): StepForm
	local out: { { key: string, value: string } } = array({})
	for _, pair in (pairs_ or {}) :: { { [any]: any } } do
		table.insert(out, { key = tostring(pair.key or pair[1]), value = tostring(pair.value or pair[2]) })
	end
	return { form = "record", pairs = out }
end

-- A body the person works in, drawn by the plugin: `opts.folds` closes
-- it until the line is clicked.
function form.tree(node: UiPiece, opts: TreeOpts?): StepForm
	local options: TreeOpts = opts or {}
	return { form = "tree", node = node, folds = options.folds == true, inset = false }
end

table.freeze(receipt)
table.freeze(form)
table.freeze(ui)

-- What a tool answers when its step has more to read than the model:
-- the model reads `text`, the step reads `data` as `call.result`.
function heiko.reply(text: any, data: any): { heiko_reply: { text: string, data: any } }
	return { heiko_reply = { text = tostring(text), data = if data == nil then json.null else data } }
end

-- `list` as a list of strings, or an error naming `what`.
function heiko._strings(list: { any }, what: string): { string }
	local out: { string } = array({})
	for _, item in list do
		if type(item) ~= "string" then
			error(`{what} is a list of names`, 0)
		end
		table.insert(out, item)
	end
	return out
end

local ACCENTS: { [string]: boolean } = table.freeze({
	orange = true,
	teal = true,
	yellow = true,
	cyan = true,
	blue = true,
	sky = true,
	purple = true,
	green = true,
} :: { [string]: boolean })

-- A plugin's semantic accent token, one of `ACCENTS`, or nil when omitted.
local function accent_of(accent: any): Accent?
	if accent == nil then
		return nil
	end
	if type(accent) ~= "string" or not ACCENTS[accent] then
		error(
			`accent \`{tostring(accent)}\` is not valid: an accent is orange, teal, yellow, cyan, blue, sky, purple or green`,
			0
		)
	end
	return accent :: Accent
end

-- A tool's kind, one of `KINDS`, or nil when it declares none.
local function kind_of(name: string, kind: any): ToolKind?
	if kind ~= nil and (type(kind) ~= "string" or not KINDS[kind]) then
		error(
			`the tool \`{name}\` has the kind \`{tostring(kind)}\`: a kind is look, search, change, run, reach or people`,
			0
		)
	end
	return kind :: ToolKind?
end

-- What the host reads of a plugin, without running its hooks.
function heiko._describe(plugin: { [string]: any }): { [string]: any }
	local settings: { [string]: any }? = plugin.settings
	local picker_auto: { [string]: any }? = plugin.picker_auto

	local tools: { ToolEntry } = array({})
	for name, tool in (plugin.tools or {}) :: { [string]: any } do
		table.insert(tools, {
			name = name,
			description = tool.description or "",
			parameters = tool.parameters or { type = "object", properties = {} },
			step = tool.step ~= nil,
			-- The argument the call is about, for its line while it runs.
			subject = if tool.subject then tostring(tool.subject) else nil,
			-- What it does (ADR 0060): look, search, change, run, reach or people.
			kind = kind_of(name, tool.kind),
			-- The boolean setting the tool is offered while it is on.
			when = if tool.when then tostring(tool.when) else nil,
			audience = tool.audience,
			exposure = tool.exposure or "direct",
			whole = if tool.whole == true then true else nil,
			output_schema = tool.output_schema,
		})
	end
	table.sort(tools, function(a: ToolEntry, b: ToolEntry): boolean
		return a.name < b.name
	end)
	local actions: { string } = array({})
	for name in (plugin.actions or {}) :: { [string]: any } do
		table.insert(actions, name)
	end
	table.sort(actions)
	local uses: { [string]: any } = plugin.uses or {}
	-- A folder is a name, read only, or `{ name, write = true }`, written
	-- too (ADR 0050, gap L).
	local files: { any }, writes: { string } = array({}), array({})
	for _, folder in (uses.files or {}) :: { any } do
		if type(folder) == "table" then
			local name = folder[1]
			if type(name) ~= "string" then
				error("a folder of uses.files is a name, or { name, write = true }", 0)
			end
			table.insert(files, name)
			if folder.write == true then
				table.insert(writes, name)
			end
		else
			table.insert(files, folder)
		end
	end
	if uses.github == true then
		for _, host in (uses.network or {}) :: { any } do
			if type(host) == "string" and string.lower(host) == "api.github.com" then
				error("uses.github already reaches api.github.com: remove it from uses.network", 0)
			end
		end
	end
	return {
		uses = {
			tools = uses.tools or array({}),
			decide = uses.decide == true,
			infer = uses.infer == true,
			github = uses.github == true,
			network = uses.network or array({}),
			secrets = uses.secrets or array({}),
			model = uses.model or json.null,
			store = uses.store == true,
			search = uses.search == true,
			transcript = uses.transcript == true,
			chats = uses.chats == true,
			owner_stores = uses.owner_stores == true,
			agents = uses.agents == true,
			files = files,
			writes = writes,
		},
		-- What can be set; `view` draws the settings page, on the host.
		settings = if settings ~= nil
			then {
				schema = settings.schema or json.null,
				default = settings.default or json.null,
			}
			else json.null,
		tools = tools,
		hooks = {
			start = plugin.start ~= nil,
			before_tool = plugin.before_tool ~= nil,
			before_request = plugin.before_request ~= nil,
			after_tool_result = plugin.after_tool_result ~= nil,
			rewrite_context = plugin.rewrite_context ~= nil,
			rewritten = plugin.rewritten ~= nil,
			before_stop = plugin.before_stop ~= nil,
			turn_end = plugin.turn_end ~= nil,
			on_event = plugin.on_event ~= nil,
			title = plugin.title ~= nil,
			notify = plugin.notify ~= nil,
			pr_draft = plugin.pr_draft ~= nil,
			owner_data = plugin.owner_data ~= nil,
			recover = plugin.recover ~= nil,
			receive_work = plugin.receive_work ~= nil,
			work_issue = plugin.work_issue ~= nil,
			run_started = plugin.run_started ~= nil,
			run_published = plugin.run_published ~= nil,
			run_end = plugin.run_end ~= nil,
			view = plugin.view ~= nil,
			settings_view = settings ~= nil and settings.view ~= nil,
			app = plugin.app ~= nil,
			page = plugin.page ~= nil,
			setup = plugin.setup ~= nil,
			models = plugin.models ~= nil,
		},
		listed_commands = plugin.listed ~= nil,
		actions = actions,
		events = plugin.events or array({}),
		audience = plugin.audience,
		commands = heiko._commands(plugin.commands),
		jobs = heiko._jobs(plugin.jobs),
		pages = heiko._names(plugin.pages),
		owner_nav = plugin.owner_nav,
		fills = plugin.fills or array({}),
		forge = if plugin.forge then heiko._forge(plugin.forge) else json.null,
		nav = plugin.nav,
		drafts = if plugin.drafts then heiko._strings(plugin.drafts, "drafts") else nil,
		accent = accent_of(plugin.accent),
		picker_auto = if picker_auto ~= nil
			then {
				decide = tostring(picker_auto.decide),
				no_decide = tostring(picker_auto.no_decide),
			}
			else json.null,
		continues = heiko._continues(plugin.continues),
	}
end

local WEEKDAYS: { [string]: boolean } = table.freeze({
	Mon = true,
	Tue = true,
	Wed = true,
	Thu = true,
	Fri = true,
	Sat = true,
	Sun = true,
} :: { [string]: boolean })

local TRIGGER_KIND_KEYS: { string } = table.freeze({ "command", "mcp", "message" })

local function poll_source(name: string, poll: any): { [string]: any }
	local shape = `trigger \`{name}\`: choose one poll source, \`app\`, \`github\` or \`tool\``
	if type(poll) ~= "table" then
		error(shape, 0)
	end
	local source = if poll.app ~= nil then "app"
		elseif poll.github ~= nil then "github"
		else "tool"
	for field in pairs(poll) do
		if field ~= source and not (source == "tool" and field == "args") then
			error(`{shape}. Unexpected field \`{tostring(field)}\``, 0)
		end
	end
	if source == "app" then
		if type(poll.app) ~= "string" or #poll.app > 40 or not string.match(poll.app, "^[a-z][a-z0-9-]*$") then
			error(`trigger \`{name}\`: an app id starts with a letter and uses up to 40 lowercase letters, digits or dashes`, 0)
		end
		return { app = poll.app }
	end
	if source == "github" then
		-- The host parses the exact repository, kind and positive number.
		return { github = poll.github }
	end
	if type(poll.tool) ~= "string" or poll.tool == "" then
		error(shape, 0)
	end
	if poll.args ~= nil and type(poll.args) ~= "table" then
		error(`trigger \`{name}\`: \`args\` is a table`, 0)
	end
	return { tool = { name = poll.tool, args = poll.args or {} } }
end

local function describe_poll(name: string, trigger: { [string]: any }): { [string]: any }
	local poll = poll_source(name, trigger.poll)
	for field in pairs(trigger) do
		if field ~= "poll" and field ~= "every" and field ~= "notify" and field ~= "items" and field ~= "key" then
			error(`trigger \`{name}\`: a poll has no \`{tostring(field)}\``, 0)
		end
	end
	if type(trigger.every) ~= "string" then
		error(`trigger \`{name}\`: a poll needs \`every\``, 0)
	end
	if trigger.notify ~= nil then
		if type(trigger.notify) ~= "function" or trigger.key ~= nil or trigger.items ~= nil then
			error(`trigger \`{name}\`: use a \`notify\` function without \`items\` or \`key\``, 0)
		end
		return { kind = "poll", every = trigger.every, poll = poll, action = "notify" }
	end
	if type(trigger.key) ~= "string" and type(trigger.key) ~= "function" then
		error(`trigger \`{name}\`: a poll needs \`key\`, a field or a function of an item`, 0)
	end
	if (trigger.items ~= nil or poll.app ~= nil or poll.github ~= nil) and type(trigger.items) ~= "function" then
		error(`trigger \`{name}\`: \`items\` is a function of the poll's result`, 0)
	end
	return { kind = "poll", every = trigger.every, poll = poll, action = "wake" }
end

-- One trigger of an agent as the host reads it, or why it is not one.
local function trigger_kind(name: string, trigger: any): { [string]: any }
	if type(trigger) ~= "table" then
		error(`trigger \`{name}\` is not a table`, 0)
	end
	-- A poll has its own `every`; a schedule is `every` or `at`.
	local kinds = 0
	if trigger.poll ~= nil or trigger.every ~= nil or trigger.at ~= nil then
		kinds += 1
	end
	for _, key in TRIGGER_KIND_KEYS do
		if trigger[key] ~= nil then
			kinds += 1
		end
	end
	if kinds ~= 1 then
		error(
			`trigger \`{name}\` must be one of: a schedule (\`every\` or \`at\`), \`command\`, \`poll\`, \`mcp\` or \`message\``,
			0
		)
	end
	if trigger.poll ~= nil then
		return describe_poll(name, trigger)
	end
	if trigger.notify ~= nil then
		error(`trigger \`{name}\`: \`notify\` requires a poll`, 0)
	end
	if trigger.mcp ~= nil then
		local mcp = trigger.mcp
		if type(mcp) ~= "table" or type(mcp.server) ~= "string" or type(mcp.uri) ~= "string" then
			error(`trigger \`{name}\`: \`mcp\` is \`\{ server = ..., uri = ... \}\``, 0)
		end
		return { kind = "mcp", server = mcp.server, uri = mcp.uri }
	end
	if trigger.message ~= nil then
		if trigger.message ~= true then
			error(`trigger \`{name}\`: \`message\` is \`true\``, 0)
		end
		return { kind = "message" }
	end
	if trigger.command ~= nil then
		if type(trigger.command) ~= "string" or not string.match(trigger.command, "^[a-z][a-z0-9_-]*$") then
			error(`trigger \`{name}\`: \`command\` must start with a lowercase letter and use lowercase letters, digits, dashes or underscores`, 0)
		end
		return {
			kind = "command",
			command = trigger.command,
			hint = if trigger.hint then tostring(trigger.hint) else nil,
		}
	end
	local days: { string } = array({})
	for _, day in (trigger.days or {}) :: { any } do
		if type(day) ~= "string" or not WEEKDAYS[day] then
			error(`trigger \`{name}\`: \`{tostring(day)}\` is not a day: Mon to Sun`, 0)
		end
		table.insert(days, day)
	end
	if trigger.every ~= nil and trigger.at ~= nil then
		error(`trigger \`{name}\`: a schedule is \`every\` or \`at\`, not both`, 0)
	end
	if trigger.every ~= nil and trigger.days ~= nil then
		error(`trigger \`{name}\`: \`days\` go with \`at\``, 0)
	end
	if trigger.every ~= nil and type(trigger.every) ~= "string" then
		error(`trigger \`{name}\`: \`every\` is a duration, like "15m"`, 0)
	end
	if trigger.at ~= nil and type(trigger.at) ~= "string" then
		error(`trigger \`{name}\`: \`at\` is a time of day, like "09:00"`, 0)
	end
	if trigger.every ~= nil then
		return { kind = "schedule", cadence = "every", every = trigger.every }
	end
	return { kind = "schedule", cadence = "daily_at", at = trigger.at, days = days }
end

-- How many keys a poll keeps: the host's too.
local POLL_KEYS = 10000

-- A poll's key of `item`: a field, or what a function of it gives.
local function poll_key(trigger: { [string]: any }, item: any): any
	local key = trigger.key
	if type(key) == "function" then
		local key_fn: (item: any) -> any = key
		return key_fn(item)
	end
	if type(item) ~= "table" then
		return nil
	end
	return item[key]
end

local function poll_trigger(agent: { [string]: any }, name: string): { [string]: any }
	local triggers: { [string]: any } = agent.triggers or {}
	local trigger = triggers[name]
	if type(trigger) ~= "table" or trigger.poll == nil then
		error(`the agent has no poll \`{tostring(name)}\``, 0)
	end
	describe_poll(name, trigger)
	return trigger
end

-- A quiet observation has no key and consumes no space in the host's history.
function heiko._poll_notice(agent: { [string]: any }, name: string, result: any): { key: string?, text: string? }
	local trigger = poll_trigger(agent, name)
	if trigger.notify == nil then
		error(`trigger \`{name}\`: this poll has no \`notify\` function`, 0)
	end
	local notify: (any) -> ...any = trigger.notify
	local values = table.pack(notify(result))
	local notice = values[1]
	local shape = `trigger \`{name}\`: \`notify\` returns nil or a single \`\{ key = ..., text = ... \}\``
	if values.n > 1 then
		error(shape, 0)
	end
	if notice == nil then
		return {}
	end
	if type(notice) ~= "table" then
		error(shape, 0)
	end
	for field in pairs(notice) do
		if field ~= "key" and field ~= "text" then
			error(shape, 0)
		end
	end
	local key, text = rawget(notice, "key"), rawget(notice, "text")
	if type(key) ~= "string" or #key > 256 or not utf8.len(key) or heiko.text.trim(key) == "" then
		error(`trigger \`{name}\`: a notice needs a nonblank string key of up to 256 bytes`, 0)
	end
	local trimmed = if type(text) == "string" and utf8.len(text) then heiko.text.trim(text) else ""
	if trimmed == "" or (utf8.len(trimmed) or math.huge) > 4000 then
		error(`trigger \`{name}\`: a notice needs nonblank text of up to 4000 characters`, 0)
	end
	return { key = key, text = trimmed }
end

-- What one result of the poll `name` holds, as the host reads it: each
-- item with its key, in order; an item without a key is left out.
function heiko._poll_items(agent: { [string]: any }, name: string, result: any): { { key: string, item: any } }
	local trigger = poll_trigger(agent, name)
	if trigger.notify ~= nil then
		error(`trigger \`{name}\`: use \`notice\` for a poll with \`notify\``, 0)
	end
	local items = result
	if trigger.items ~= nil then
		local items_fn: (result: any) -> any = trigger.items
		items = items_fn(result)
	end
	if type(items) ~= "table" then
		error(`trigger \`{name}\`: the poll's items are a list, not {type(items)}`, 0)
	end
	local out: { { key: string, item: any } } = array({})
	for _, item in items :: { any } do
		local key = poll_key(trigger, item)
		if key ~= nil then
			table.insert(out, { key = tostring(key), item = item })
		end
	end
	return out
end

-- The host reads the declared triggers before activation.
function heiko._describe_agent(
	agent: { [string]: any }
): { triggers: { { name: string, kind: { [string]: any } } } }
	local names: { string } = {}
	for name in (agent.triggers or {}) :: { [any]: any } do
		if type(name) ~= "string" then
			error("a trigger's name is a string", 0)
		end
		table.insert(names, name)
	end
	table.sort(names)
	local triggers: { { name: string, kind: { [string]: any } } } = array({})
	local commands: { [string]: string } = {}
	for _, name in names do
		local kind = trigger_kind(name, agent.triggers[name])
		if kind.kind == "command" then
			local previous = commands[kind.command]
			if previous then
				error(`triggers {previous} and {name} use the same command {kind.command}`, 0)
			end
			commands[kind.command] = name
		end
		table.insert(triggers, { name = name, kind = kind })
	end
	return { triggers = triggers }
end

-- The `ctx` a hook gets, from what the host sends; a test gives its own
-- tools.
-- What a tool of the plugin's own answers, as text for the model: its
-- text, or its value as JSON.
local function tool_text(value: any): string
	if type(value) == "string" then
		return value
	end
	-- `heiko.result(text)`.
	if type(value) == "table" and type(value.text) == "string" and type(value.flag) == "boolean" then
		return value.text
	end
	-- `heiko.reply(text, data)`.
	if type(value) == "table" and type(value.heiko_reply) == "table" then
		return value.heiko_reply.text
	end
	if value == nil then
		return "null"
	end
	return json.encode(value)
end

-- Commands, awaiting them, and a plugin's actor (ADR 0056).
load_module("heiko_actor")(heiko, { tool_text = tool_text })

-- The standard part (`plugins/heiko-std`): `heiko.text`, `heiko.count`,
-- `heiko.values`, `heiko.store`, `heiko.files`, `heiko.http`, `heiko.decide`,
-- `heiko.infer`, `heiko.find_model`, `heiko.now`, `heiko.now_ms`,
-- `heiko.time`, `heiko.compaction`, and `heiko.tests`.
local STD_PARTS: { string } = table.freeze({
	"text",
	"schema",
	"args",
	"ui",
	"count",
	"values",
	"store",
	"search",
	"files",
	"http",
	"github",
	"decide",
	"infer",
	"clock",
	"compaction",
	"tests",
})

for _, part in STD_PARTS do
	load_module(`heiko_{part}`)(heiko)
end

heiko._POLL_KEYS = POLL_KEYS

return heiko
