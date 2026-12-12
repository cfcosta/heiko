-- Pure state machines and layout builders used by both SDKs.
local function install_pure(heiko, array, copy)
	local ui = heiko.ui
	-- State machines (ADR 0054): a machine holds no state. A state is a
	-- plain table, `{ state = "<tag>", ...fields }`, kept where the plugin
	-- keeps state, so it persists and replicates; `step` moves it.
	local Machine = {}
	Machine.__index = Machine

	-- `fields` of a tag as a set: `name` required, `name?` optional. `key`
	-- is the field that names the tag.
	local function field_set(tag, fields, key)
		if type(fields) ~= "table" then
			error("heiko.machine: the state `" .. tostring(tag) .. "` needs a list of fields", 3)
		end
		local set = {}
		for _, field in ipairs(fields) do
			local name, optional = tostring(field), false
			if string.sub(name, -1) == "?" then
				name, optional = string.sub(name, 1, -2), true
			end
			if name == key then
				error("heiko.machine: `" .. key .. "` names the tag, not a field of `" .. tag .. "`", 3)
			end
			set[name] = optional and "optional" or "required"
		end
		return set
	end

	-- A machine: `states` (each tag's fields), `initial` (a state), `on`
	-- (by event, then by the tag it leaves: a function of the state and the
	-- event giving the next state and its effects), and optionally `effects`
	-- (the names effects may have), `strict` (an event with no arm is an
	-- error, not a step that changes nothing) and `tag` (the field that names
	-- a state's tag, `state` unless said: data kept before can keep its own).
	function heiko.machine(spec)
		if type(spec) ~= "table" or type(spec.states) ~= "table" or type(spec.on) ~= "table" then
			error("heiko.machine needs `states` and `on`", 2)
		end
		local machine = setmetatable({
			fields = {},
			on = {},
			strict = spec.strict == true,
			tag = spec.tag and tostring(spec.tag) or "state",
		}, Machine)
		for tag, fields in pairs(spec.states) do
			machine.fields[tostring(tag)] = field_set(tostring(tag), fields, machine.tag)
		end
		for event, arms in pairs(spec.on) do
			if type(arms) ~= "table" then
				error("heiko.machine: the event `" .. tostring(event) .. "` needs its arms, by state", 2)
			end
			local expanded = {}
			local wildcard = nil
			for tag, arm in pairs(arms) do
				if type(arm) ~= "function" then
					error("heiko.machine: `" .. event .. "` from `" .. tostring(tag) .. "` is no function", 2)
				end
				if tag == "*" then
					wildcard = arm
				elseif type(tag) == "string" and string.find(tag, "|", 1, true) ~= nil then
					if string.sub(tag, 1, 1) == "|" or string.sub(tag, -1) == "|" or string.find(tag, "||", 1, true) ~= nil then
						error("heiko.machine: `" .. event .. "` has an empty state name in `" .. tag .. "`", 2)
					end
					for part in string.gmatch(tag, "[^|]+") do
						if machine.fields[part] == nil then
							error("heiko.machine: `" .. event .. "` leaves `" .. tostring(part) .. "`, which is no state", 2)
						end
						if expanded[part] ~= nil then
							error("heiko.machine: `" .. event .. "` lists `" .. part .. "` twice", 2)
						end
						expanded[part] = arm
					end
				else
					if machine.fields[tag] == nil then
						error("heiko.machine: `" .. event .. "` leaves `" .. tostring(tag) .. "`, which is no state", 2)
					end
					if expanded[tag] ~= nil then
						error("heiko.machine: `" .. event .. "` lists `" .. tostring(tag) .. "` twice", 2)
					end
					expanded[tag] = arm
				end
			end
			if wildcard ~= nil then
				for tag in pairs(machine.fields) do
					if expanded[tag] == nil then
						expanded[tag] = wildcard
					end
				end
			end
			machine.on[tostring(event)] = expanded
		end
		if spec.effects ~= nil then
			machine.effects = {}
			for _, name in ipairs(spec.effects) do
				machine.effects[tostring(name)] = true
			end
		end
		local ok, why = machine:shape(spec.initial)
		if not ok then
			error("heiko.machine: `initial` " .. why, 2)
		end
		machine.initial = spec.initial
		return machine
	end

	-- Whether `state` is in shape: a known tag, and exactly its fields.
	-- Returns false and why when it is not.
	function Machine:shape(state)
		if type(state) ~= "table" then
			return false, "is " .. type(state) .. ", not a state"
		end
		local tag = state[self.tag]
		local fields = self.fields[tag]
		if fields == nil then
			return false, "names no state: `" .. tostring(tag) .. "`"
		end
		for key in pairs(state) do
			if key ~= self.tag and fields[key] == nil then
				return false, "of `" .. tag .. "` has `" .. tostring(key) .. "`, which it does not carry"
			end
		end
		for name, kind in pairs(fields) do
			if kind == "required" and state[name] == nil then
				return false, "of `" .. tag .. "` lacks `" .. name .. "`"
			end
		end
		return true
	end

	-- Whether `state` is the tag `tag`.
	function Machine:is(state, tag)
		return type(state) == "table" and state[self.tag] == tag
	end

	-- The states' tags, sorted.
	function Machine:tags()
		local tags = {}
		for tag in pairs(self.fields) do
			table.insert(tags, tag)
		end
		table.sort(tags)
		return tags
	end

	-- The events, sorted.
	function Machine:events()
		local events = {}
		for event in pairs(self.on) do
			table.insert(events, event)
		end
		table.sort(events)
		return events
	end

	-- Whether `event` has an arm from `state`'s tag.
	function Machine:handles(state, event)
		local arms = self.on[event]
		return arms ~= nil and type(state) == "table" and arms[state[self.tag]] ~= nil
	end

	-- The state after `event` (a table whose `event` names it) from
	-- `state` (nil: `initial`), and the effects to carry out. An event with
	-- no arm from the state changes nothing, unless the machine is strict.
	function Machine:step(state, event)
		if state == nil then
			state = copy(self.initial)
		end
		local ok, why = self:shape(state)
		if not ok then
			error("heiko.machine: the state " .. why, 2)
		end
		if type(event) ~= "table" or type(event.event) ~= "string" then
			error("heiko.machine: an event is a table whose `event` names it", 2)
		end
		local from = state[self.tag]
		local arms = self.on[event.event]
		local arm = arms and arms[from]
		if arm == nil then
			if self.strict then
				error("heiko.machine: `" .. event.event .. "` has no arm from `" .. from .. "`", 2)
			end
			return state, {}
		end
		local next, effects = arm(state, event)
		ok, why = self:shape(next)
		if not ok then
			error("heiko.machine: `" .. event.event .. "` from `" .. from .. "` gave a state that " .. why, 2)
		end
		effects = effects or {}
		if type(effects) ~= "table" then
			error("heiko.machine: `" .. event.event .. "` from `" .. from .. "` gave effects that are no list", 2)
		end
		for _, effect in ipairs(effects) do
			local name = type(effect) == "table" and effect[1] or effect
			if type(name) ~= "string" then
				error("heiko.machine: an effect of `" .. event.event .. "` is named by no string", 2)
			end
			if self.effects ~= nil and not self.effects[name] then
				error("heiko.machine: `" .. event.event .. "` gave the effect `" .. name .. "`, which the machine does not declare", 2)
			end
		end
		return next, effects
	end

	local function pieces(children)
		local out = array({})
		for _, child in ipairs(children or {}) do
			if type(child) == "string" then
				child = ui.text(child)
			end
			table.insert(out, child)
		end
		return out
	end

	function ui.text(text)
		return { piece = "text", text = tostring(text) }
	end

	-- Whether a piece's flag is set: `true`, or left out.
	local function flag(value, what)
		if value ~= nil and type(value) ~= "boolean" then
			error(what .. " is true or false, not " .. tostring(value), 3)
		end
		return value == true
	end

	-- A count; `hot` is one that needs the person.
	function ui.badge(text, hot)
		return { piece = "badge", text = tostring(text), hot = flag(hot, "a badge's hot") }
	end

	function ui.stack(children)
		return { piece = "stack", children = pieces(children) }
	end

	function ui.row(children)
		return { piece = "row", children = pieces(children) }
	end

	-- Lay out dependency links between ordered member IDs. Both Issues views
	-- supply their own confirmed members and read each participant's blockers.
	function ui.dependency_layout(members, predecessors, complete)
		local member = {}
		for _, id in ipairs(members) do
			member[id] = true
		end
		-- Each member's depth: the longest way to it through blockers.
		local depth = {}
		local function depth_of(id, seen)
			if depth[id] then
				return depth[id]
			end
			seen = seen or {}
			if seen[id] then
				return 0
			end
			seen[id] = true
			local d = 0
			for _, by in ipairs(predecessors(id)) do
				if member[by] then
					d = math.max(d, depth_of(by, seen) + 1)
				end
			end
			depth[id] = d
			return d
		end
		local deepest = 0
		for _, id in ipairs(members) do
			deepest = math.max(deepest, depth_of(id))
		end
		local rows = {}
		for _, id in ipairs(members) do
			rows[depth[id]] = rows[depth[id]] or {}
			table.insert(rows[depth[id]], id)
		end
		-- The critical way: back from the deepest member not Done.
		local critical = {}
		local last
		for _, id in ipairs(members) do
			if not complete(id) and (last == nil or depth[id] > depth[last]) then
				last = id
			end
		end
		while last do
			critical[last] = true
			local before
			for _, by in ipairs(predecessors(last)) do
				if member[by] and depth[by] == depth[last] - 1 then
					before = by
				end
			end
			last = before
		end
		local nodes, edges = {}, {}
		for d = 0, deepest do
			local here = rows[d] or {}
			for n, id in ipairs(here) do
				local finished = complete(id)
				table.insert(nodes, {
					id = id,
					label = id,
					x = (d + 0.5) / (deepest + 1),
					y = n / (#here + 1),
					tone = finished and "good" or (critical[id] and "warn" or "neutral"),
					focus = critical[id] == true and not finished,
				})
				for _, by in ipairs(predecessors(id)) do
					if member[by] then
						table.insert(edges, { by, id })
					end
				end
			end
		end

		local done = 0
		for _, id in ipairs(members) do
			if complete(id) then
				done += 1
			end
		end
		return { nodes = nodes, edges = edges, done = done, total = #members }
	end

	return pieces, flag
end
