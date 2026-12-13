-- What memory reaches of the host, as awaited commands (ADR 0056, ADR 0058).
local heiko = require("heiko")

local CHUNK = 64

local function batch_run(commands)
	local out = {}
	for i = 1, #commands, CHUNK do
		local slice = {}
		for j = i, math.min(i + CHUNK - 1, #commands) do
			table.insert(slice, commands[j])
		end
		local answers = heiko.all(slice)
		for _, answer in ipairs(answers) do
			table.insert(out, answer)
		end
	end
	return out
end

local function batch_map(items, build, parse)
	if #items == 0 then
		return {}
	end
	local commands = {}
	for i, item in ipairs(items) do
		commands[i] = build(item)
	end
	local answers = batch_run(commands)
	local out = {}
	for i, answer in ipairs(answers) do
		out[i] = parse(answer)
	end
	return out
end

local files = table.clone(heiko.files)

-- Lists each directory in `dirs` in batched `heiko.all` rounds, returning
-- an entry list (or `{}` on error) in the same order.
function files.list_many(dirs)
	return batch_map(dirs, heiko.cmd.files.list, function(answer)
		if answer.ok and type(answer.values) == "table" and type(answer.values[1]) == "table" then
			return answer.values[1]
		end
		return {}
	end)
end

-- Reads each `{ path, options }` spec in batched `heiko.all` rounds, returning
-- `{ ok = true, text = ... }` or `{ ok = false, error = ... }` in order.
function files.read_many(specs)
	return batch_map(specs, function(spec)
		return heiko.cmd.files.read(spec.path, spec.options)
	end, function(answer)
		if answer.ok and type(answer.values) == "table" and type(answer.values[1]) == "string" then
			return { ok = true, text = answer.values[1] }
		end
		return { ok = false, error = answer.error }
	end)
end

-- Resolves the Git remote of each path in `paths` in batched `heiko.all`
-- rounds, returning `{ ok = true, url = ... }` or `{ ok = false, error = ... }`
-- in order.
function files.remote_many(paths)
	return batch_map(paths, heiko.cmd.files.remote, function(answer)
		if answer.ok then
			local found = type(answer.values) == "table" and answer.values[1] or nil
			return { ok = true, url = type(found) == "table" and found.url or nil }
		end
		return { ok = false, error = answer.error }
	end)
end

-- Decodes each Claude Code encoded project name in `names` in batched
-- `heiko.all` rounds, returning the matched directory path or nil in order.
function files.decode_many(names)
	return batch_map(names, heiko.cmd.files.decode_path, function(answer)
		if answer.ok and type(answer.values) == "table" and type(answer.values[1]) == "string" then
			return answer.values[1]
		end
		return nil
	end)
end

-- Writes each `{ path, text }` spec in batched `heiko.all` rounds, raising
-- the first error if any write fails.
function files.write_many(writes)
	batch_map(writes, function(spec)
		return heiko.cmd.files.write(spec.path, spec.text)
	end, function(answer)
		if not answer.ok then
			error(tostring(answer.error), 0)
		end
		return true
	end)
end

return { files = files }
