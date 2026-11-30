-- Optimistic compare-and-swap store transactions for heiko-issues (ADR 0048,
-- ADR 0056). Pure store reads/writes commit together while `rev` matches what
-- was read first; external side effects (`cmd.allow`, `cmd.chats.*`) MUST run
-- outside `atomic` / `run_tx` so retries never duplicate dialogs or chats.

local heiko = require("heiko")
local cmd = heiko.cmd

local M = {}

local DELETED = {}
local pending = setmetatable({}, { __mode = "k" })

local function writes()
	return pending[coroutine.running()]
end

local function give(key, value)
	if value == DELETED then
		heiko.give(cmd.store.delete(key))
	else
		heiko.give(cmd.store.put(key, value))
	end
end

local function write(key, value)
	local w = writes()
	if w == nil then
		give(key, value)
		return
	end
	if w.values[key] == nil then
		table.insert(w.order, key)
	end
	w.values[key] = value
end

-- The plugin's store, as the issues module reads it: each read awaited, and
-- writes buffered until the active transaction commits atomically.
M.STORE = {
	get = function(key)
		local w = writes()
		local mine = w and w.values[key]
		if mine == DELETED then
			return nil
		elseif mine ~= nil then
			return heiko.values.copy(mine)
		elseif w and w.read[key] ~= nil then
			return heiko.values.copy(w.read[key] or nil)
		end
		return heiko.await(cmd.store.get(key))
	end,
	list = function(prefix)
		local listed = heiko.await(cmd.store.list(prefix)) or {}
		local w = writes()
		if w == nil then
			return listed
		end
		local out, seen = {}, {}
		for _, kept in ipairs(listed) do
			seen[kept.key] = true
			local mine = w.values[kept.key]
			if mine == nil then
				table.insert(out, kept)
			elseif mine ~= DELETED then
				table.insert(out, { key = kept.key, value = heiko.values.copy(mine) })
			end
		end
		for _, key in ipairs(w.order) do
			local mine = w.values[key]
			if not seen[key] and mine ~= DELETED and string.sub(key, 1, #prefix) == prefix then
				table.insert(out, { key = key, value = heiko.values.copy(mine) })
			end
		end
		table.sort(out, function(x, y)
			return x.key < y.key
		end)
		return out
	end,
	put = function(key, value)
		write(key, heiko.values.copy(value))
	end,
	delete = function(key)
		write(key, DELETED)
	end,
}

-- Bumps `rev` inside the active store transaction so pages redraw.
function M.bump(store)
	store = store or M.STORE
	store.put("rev", (store.get("rev") or 0) + 1)
end

-- How many times a pure store transaction retries when another run moved `rev`.
local TRIES = 8

-- Runs `f(store)` inside an optimistic CAS transaction keyed on `rev`, rolling
-- back `model` in place on retry when `model` is provided.
function M.run_tx(model, f)
	local thread = coroutine.running()
	if pending[thread] ~= nil then
		return f(M.STORE)
	end
	local before = model and json.encode(model) or nil
	for _ = 1, TRIES do
		local rev = heiko.await(cmd.store.get("rev"))
		pending[thread] = { values = {}, order = {}, read = { rev = if rev == nil then false else rev } }
		local results = table.pack(pcall(f, M.STORE))
		local w = pending[thread]
		pending[thread] = nil
		if not results[1] then
			if heiko.await(cmd.store.get("rev")) == rev then
				error(results[2], 0)
			end
		else
			if #w.order == 0 then
				return table.unpack(results, 2, results.n)
			end
			local put, delete = {}, array({})
			for _, key in ipairs(w.order) do
				local value = w.values[key]
				if value == DELETED then
					table.insert(delete, key)
				else
					put[key] = value
				end
			end
			local expect = { rev = if rev == nil then json.null else rev }
			if heiko.await(cmd.store.commit({ expect = expect, put = put, delete = delete })) then
				return table.unpack(results, 2, results.n)
			end
		end
		if before ~= nil and model ~= nil then
			local was = json.decode(before)
			table.clear(model)
			for key, value in pairs(was) do
				model[key] = value
			end
		end
	end
	error("the issues kept changing under this call; try it again", 0)
end

-- Wraps a hook `(input, model, env)` in `run_tx`. Only for pure store hooks
-- with no external side effects.
function M.atomic(f)
	return function(input, model, env)
		return M.run_tx(model, function()
			return f(input, model, env)
		end)
	end
end

return M
