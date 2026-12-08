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

local files = table.clone(heiko.files)

-- Lists each directory in `dirs` in batched `heiko.all` rounds, returning
-- an entry list (or `{}` on error) in the same order.
function files.list_many(dirs)
	if #dirs == 0 then
		return {}
	end
	local commands = {}
	for i, dir in ipairs(dirs) do
		commands[i] = heiko.cmd.files.list(dir)
	end
	local answers = batch_run(commands)
	local out = {}
	for i, answer in ipairs(answers) do
		if answer.ok and type(answer.values) == "table" and type(answer.values[1]) == "table" then
			out[i] = answer.values[1]
		else
			out[i] = {}
		end
	end
	return out
end

-- Reads each `{ path, options }` spec in batched `heiko.all` rounds, returning
-- `{ ok = true, text = ... }` or `{ ok = false, error = ... }` in order.
function files.read_many(specs)
	if #specs == 0 then
		return {}
	end
	local commands = {}
	for i, spec in ipairs(specs) do
		commands[i] = heiko.cmd.files.read(spec.path, spec.options)
	end
	local answers = batch_run(commands)
	local out = {}
	for i, answer in ipairs(answers) do
		if answer.ok and type(answer.values) == "table" and type(answer.values[1]) == "string" then
			out[i] = { ok = true, text = answer.values[1] }
		else
			out[i] = { ok = false, error = answer.error }
		end
	end
	return out
end

-- Resolves the Git remote of each path in `paths` in batched `heiko.all`
-- rounds, returning `{ ok = true, url = ... }` or `{ ok = false, error = ... }`
-- in order.
function files.remote_many(paths)
	if #paths == 0 then
		return {}
	end
	local commands = {}
	for i, path in ipairs(paths) do
		commands[i] = heiko.cmd.files.remote(path)
	end
	local answers = batch_run(commands)
	local out = {}
	for i, answer in ipairs(answers) do
		if answer.ok then
			local found = type(answer.values) == "table" and answer.values[1] or nil
			out[i] = { ok = true, url = type(found) == "table" and found.url or nil }
		else
			out[i] = { ok = false, error = answer.error }
		end
	end
	return out
end

-- Decodes each Claude Code encoded project name in `names` in batched
-- `heiko.all` rounds, returning the matched directory path or nil in order.
function files.decode_many(names)
	if #names == 0 then
		return {}
	end
	local commands = {}
	for i, name in ipairs(names) do
		commands[i] = heiko.cmd.files.decode_path(name)
	end
	local answers = batch_run(commands)
	local out = {}
	for i, answer in ipairs(answers) do
		if answer.ok and type(answer.values) == "table" and type(answer.values[1]) == "string" then
			out[i] = answer.values[1]
		else
			out[i] = nil
		end
	end
	return out
end

-- Writes each `{ path, text }` spec in batched `heiko.all` rounds, raising
-- the first error if any write fails.
function files.write_many(writes)
	if #writes == 0 then
		return
	end
	local commands = {}
	for i, spec in ipairs(writes) do
		commands[i] = heiko.cmd.files.write(spec.path, spec.text)
	end
	local answers = batch_run(commands)
	for _, answer in ipairs(answers) do
		if not answer.ok then
			error(tostring(answer.error), 0)
		end
	end
end

return { files = files }
