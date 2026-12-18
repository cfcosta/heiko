--!strict
-- Pure state machines and layout builders used by both SDKs.

type FieldKind = "required" | "optional"
type FieldMap = { [string]: FieldKind }
type StateTable = { [string]: any }
type EventTable = { event: string, [string]: any }
type EffectEntry = string | { any }
type ArmFn = (state: StateTable, event: EventTable) -> (StateTable, { EffectEntry }?)

type MachineSpec = {
	states: { [string]: { string } },
	initial: StateTable,
	on: { [string]: { [string]: ArmFn } },
	effects: { string }?,
	strict: boolean?,
	tag: string?,
}

type MachineData = {
	fields: { [string]: FieldMap },
	on: { [string]: { [string]: ArmFn } },
	strict: boolean,
	tag: string,
	effects: { [string]: boolean }?,
	initial: StateTable,
}

type MachineMethods = {
	__index: MachineMethods,
	shape: (self: Machine, state: any) -> (boolean, string?),
	is: (self: Machine, state: any, tag: string) -> boolean,
	tags: (self: Machine) -> { string },
	events: (self: Machine) -> { string },
	handles: (self: Machine, state: any, event: string) -> boolean,
	step: (self: Machine, state: StateTable?, event: EventTable) -> (StateTable, { EffectEntry }),
}

type Machine = typeof(setmetatable({} :: MachineData, {} :: MachineMethods))

type Piece = { piece: string, [string]: any }
type DependencyTone = "good" | "warn" | "neutral"
type DependencyNode = {
	id: string,
	label: string,
	x: number,
	y: number,
	tone: DependencyTone,
	focus: boolean,
}
type DependencyLayout = {
	nodes: { DependencyNode },
	edges: { { string } },
	done: number,
	total: number,
}

type ArrayFn = <T>({ T }) -> { T }
type CopyFn = (value: any) -> any
type PureHeikoHost = {
	ui: { [string]: any },
	machine: ((spec: MachineSpec) -> Machine)?,
}

local function install_pure(
	heiko: PureHeikoHost,
	array_fn: ArrayFn,
	copy_fn: CopyFn
): ((children: { any }?) -> { Piece }, (value: any, what: string) -> boolean)
	local ui: { [string]: any } = heiko.ui
	-- State machines (ADR 0054): a machine holds no state. A state is a
	-- plain table, `{ state = "<tag>", ...fields }`, kept where the plugin
	-- keeps state, so it persists and replicates; `step` moves it.
	local Machine = {} :: MachineMethods
	Machine.__index = Machine

	-- `fields` of a tag as a set: `name` required, `name?` optional. `key`
	-- is the field that names the tag.
	local function field_set(tag: string, fields: any, key: string): FieldMap
		if type(fields) ~= "table" then
			error(`heiko.machine: the state \`{tag}\` needs a list of fields`, 3)
		end
		local set: FieldMap = {}
		for _, field in fields :: { any } do
			local name = tostring(field)
			local optional = false
			if string.sub(name, -1) == "?" then
				name = string.sub(name, 1, -2)
				optional = true
			end
			if name == key then
				error(`heiko.machine: \`{key}\` names the tag, not a field of \`{tag}\``, 3)
			end
			set[name] = if optional then "optional" else "required"
		end
		return set
	end

	-- A machine: `states` (each tag's fields), `initial` (a state), `on`
	-- (by event, then by the tag it leaves: a function of the state and the
	-- event giving the next state and its effects), and optionally `effects`
	-- (the names effects may have), `strict` (an event with no arm is an
	-- error, not a step that changes nothing) and `tag` (the field that names
	-- a state's tag, `state` unless said: data kept before can keep its own).
	function heiko.machine(spec: MachineSpec): Machine
		if type(spec) ~= "table" or type(spec.states) ~= "table" or type(spec.on) ~= "table" then
			error("heiko.machine needs `states` and `on`", 2)
		end
		local tag_field = if spec.tag then tostring(spec.tag) else "state"
		local machine_data: MachineData = {
			fields = {},
			on = {},
			strict = spec.strict == true,
			tag = tag_field,
			effects = nil,
			initial = spec.initial,
		}
		local machine = setmetatable(machine_data, Machine)
		for tag, fields in spec.states :: { [any]: any } do
			local tag_name = tostring(tag)
			machine.fields[tag_name] = field_set(tag_name, fields, machine.tag)
		end
		for event, arms in spec.on :: { [any]: any } do
			local event_name = tostring(event)
			if type(arms) ~= "table" then
				error(`heiko.machine: the event \`{event_name}\` needs its arms, by state`, 2)
			end
			local expanded: { [string]: ArmFn } = {}
			local wildcard: ArmFn? = nil
			for tag, arm in arms :: { [any]: any } do
				local tag_name = tostring(tag)
				if type(arm) ~= "function" then
					error(`heiko.machine: \`{event_name}\` from \`{tag_name}\` is no function`, 2)
				end
				local arm_fn: ArmFn = arm
				if tag == "*" then
					wildcard = arm_fn
				elseif type(tag) == "string" and string.find(tag, "|", 1, true) ~= nil then
					if
						string.sub(tag, 1, 1) == "|"
						or string.sub(tag, -1) == "|"
						or string.find(tag, "||", 1, true) ~= nil
					then
						error(`heiko.machine: \`{event_name}\` has an empty state name in \`{tag}\``, 2)
					end
					for part in string.gmatch(tag, "[^|]+") do
						if machine.fields[part] == nil then
							error(`heiko.machine: \`{event_name}\` leaves \`{part}\`, which is no state`, 2)
						end
						if expanded[part] ~= nil then
							error(`heiko.machine: \`{event_name}\` lists \`{part}\` twice`, 2)
						end
						expanded[part] = arm_fn
					end
				else
					if machine.fields[tag_name] == nil then
						error(`heiko.machine: \`{event_name}\` leaves \`{tag_name}\`, which is no state`, 2)
					end
					if expanded[tag_name] ~= nil then
						error(`heiko.machine: \`{event_name}\` lists \`{tag_name}\` twice`, 2)
					end
					expanded[tag_name] = arm_fn
				end
			end
			if wildcard ~= nil then
				for tag in machine.fields do
					if expanded[tag] == nil then
						expanded[tag] = wildcard
					end
				end
			end
			machine.on[event_name] = expanded
		end
		if spec.effects ~= nil then
			local allowed: { [string]: boolean } = {}
			for _, name in spec.effects do
				allowed[tostring(name)] = true
			end
			machine.effects = allowed
		end
		local ok, why = machine:shape(spec.initial)
		if not ok then
			error(`heiko.machine: \`initial\` {why or ""}`, 2)
		end
		machine.initial = spec.initial
		return machine
	end

	-- Whether `state` is in shape: a known tag, and exactly its fields.
	-- Returns false and why when it is not.
	function Machine:shape(state: any): (boolean, string?)
		if type(state) ~= "table" then
			return false, `is {type(state)}, not a state`
		end
		local tbl: StateTable = state
		local tag = tbl[self.tag]
		local fields = if type(tag) == "string" then self.fields[tag] else nil
		if fields == nil then
			return false, `names no state: \`{tostring(tag)}\``
		end
		local tag_name = tag :: string
		for key in tbl do
			if key ~= self.tag and fields[key] == nil then
				return false, `of \`{tag_name}\` has \`{tostring(key)}\`, which it does not carry`
			end
		end
		for name, kind in fields do
			if kind == "required" and tbl[name] == nil then
				return false, `of \`{tag_name}\` lacks \`{name}\``
			end
		end
		return true, nil
	end

	-- Whether `state` is the tag `tag`.
	function Machine:is(state: any, tag: string): boolean
		return type(state) == "table" and (state :: StateTable)[self.tag] == tag
	end

	-- The states' tags, sorted.
	function Machine:tags(): { string }
		local tags: { string } = {}
		for tag in self.fields do
			table.insert(tags, tag)
		end
		table.sort(tags)
		return tags
	end

	-- The events, sorted.
	function Machine:events(): { string }
		local events: { string } = {}
		for event in self.on do
			table.insert(events, event)
		end
		table.sort(events)
		return events
	end

	-- Whether `event` has an arm from `state`'s tag.
	function Machine:handles(state: any, event: string): boolean
		local arms = self.on[event]
		if arms == nil or type(state) ~= "table" then
			return false
		end
		local tag = (state :: StateTable)[self.tag]
		return type(tag) == "string" and arms[tag] ~= nil
	end

	-- The state after `event` (a table whose `event` names it) from
	-- `state` (nil: `initial`), and the effects to carry out. An event with
	-- no arm from the state changes nothing, unless the machine is strict.
	function Machine:step(state: StateTable?, event: EventTable): (StateTable, { EffectEntry })
		local current: StateTable = if state == nil then copy_fn(self.initial) else state
		local ok, why = self:shape(current)
		if not ok then
			error(`heiko.machine: the state {why or ""}`, 2)
		end
		if type(event) ~= "table" or type(event.event) ~= "string" then
			error("heiko.machine: an event is a table whose `event` names it", 2)
		end
		local from = current[self.tag] :: string
		local arms = self.on[event.event]
		local arm = if arms ~= nil then arms[from] else nil
		if arm == nil then
			if self.strict then
				error(`heiko.machine: \`{event.event}\` has no arm from \`{from}\``, 2)
			end
			return current, {}
		end
		local next_state, effects = arm(current, event)
		ok, why = self:shape(next_state)
		if not ok then
			error(`heiko.machine: \`{event.event}\` from \`{from}\` gave a state that {why or ""}`, 2)
		end
		local out_effects: { EffectEntry } = if effects == nil then {} else effects
		if type(out_effects) ~= "table" then
			error(`heiko.machine: \`{event.event}\` from \`{from}\` gave effects that are no list`, 2)
		end
		for _, effect in out_effects do
			local name = if type(effect) == "table" then (effect :: { any })[1] else effect
			if type(name) ~= "string" then
				error(`heiko.machine: an effect of \`{event.event}\` is named by no string`, 2)
			end
			if self.effects ~= nil and not self.effects[name] then
				error(
					`heiko.machine: \`{event.event}\` gave the effect \`{name}\`, which the machine does not declare`,
					2
				)
			end
		end
		return next_state, out_effects
	end

	local function pieces(children: { any }?): { Piece }
		local out: { Piece } = array_fn({} :: { Piece })
		if children == nil then
			return out
		end
		for _, child in children do
			local item: Piece = if type(child) == "string" then ui.text(child) else child
			table.insert(out, item)
		end
		return out
	end

	function ui.text(text: any): Piece
		return { piece = "text", text = tostring(text) }
	end

	-- Whether a piece's flag is set: `true`, or left out.
	local function flag(value: any, what: string): boolean
		if value ~= nil and type(value) ~= "boolean" then
			error(`{what} is true or false, not {tostring(value)}`, 3)
		end
		return value == true
	end

	-- A count; `hot` is one that needs the person.
	function ui.badge(text: any, hot: boolean?): Piece
		return { piece = "badge", text = tostring(text), hot = flag(hot, "a badge's hot") }
	end

	function ui.stack(children: { any }?): Piece
		return { piece = "stack", children = pieces(children) }
	end

	function ui.row(children: { any }?): Piece
		return { piece = "row", children = pieces(children) }
	end

	-- Lay out dependency links between ordered member IDs. Both Issues views
	-- supply their own confirmed members and read each participant's blockers.
	function ui.dependency_layout(
		members: { string },
		predecessors: (id: string) -> { string },
		complete: (id: string) -> boolean
	): DependencyLayout
		local member: { [string]: boolean } = {}
		for _, id in members do
			member[id] = true
		end
		-- Each member's depth: the longest way to it through blockers.
		local depth: { [string]: number } = {}
		local function depth_of(id: string, seen: { [string]: boolean }?): number
			local cached = depth[id]
			if cached ~= nil then
				return cached
			end
			local visited: { [string]: boolean } = if seen ~= nil then seen else {}
			if visited[id] then
				return 0
			end
			visited[id] = true
			local d = 0
			for _, by in predecessors(id) do
				if member[by] then
					d = math.max(d, depth_of(by, visited) + 1)
				end
			end
			depth[id] = d
			return d
		end
		local deepest = 0
		for _, id in members do
			deepest = math.max(deepest, depth_of(id))
		end
		local rows: { [number]: { string } } = {}
		for _, id in members do
			local d = depth[id]
			local row = rows[d]
			if row == nil then
				row = {}
				rows[d] = row
			end
			table.insert(row, id)
		end
		-- The critical way: back from the deepest member not Done.
		local critical: { [string]: boolean } = {}
		local last: string? = nil
		for _, id in members do
			if not complete(id) and (last == nil or depth[id] > depth[last]) then
				last = id
			end
		end
		while last ~= nil do
			local current_id = last
			critical[current_id] = true
			local before: string? = nil
			for _, by in predecessors(current_id) do
				if member[by] and depth[by] == depth[current_id] - 1 then
					before = by
				end
			end
			last = before
		end
		local nodes: { DependencyNode } = {}
		local edges: { { string } } = {}
		for d = 0, deepest do
			local here = rows[d] or {}
			for n, id in here do
				local finished = complete(id)
				local tone: DependencyTone = if finished
					then "good"
					elseif critical[id] then "warn"
					else "neutral"
				table.insert(nodes, {
					id = id,
					label = id,
					x = (d + 0.5) / (deepest + 1),
					y = n / (#here + 1),
					tone = tone,
					focus = critical[id] == true and not finished,
				})
				for _, by in predecessors(id) do
					if member[by] then
						table.insert(edges, { by, id })
					end
				end
			end
		end

		local done = 0
		for _, id in members do
			if complete(id) then
				done += 1
			end
		end
		return { nodes = nodes, edges = edges, done = done, total = #members }
	end

	return pieces, flag
end
