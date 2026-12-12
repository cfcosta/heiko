-- `heiko.store`: the plugin's store in the project, awaited (ADR
-- 0056). A read waits for its answer; a write is given, and lands when
-- the step ends, before the next read. Only a hook may call these, in a
-- plugin whose `uses` has `store`.

return function(heiko)
-- The store `commands` make commands for, as calls.
local function awaited(commands)
	local store = {}

	-- The value of `key`, or nil.
	function store.get(key)
		return heiko.await(commands.get(key))
	end

	-- The values of `keys` in one round-trip, by key (missing keys omitted).
	function store.get_many(keys)
		if keys == nil or #keys == 0 then
			return {}
		end
		return heiko.await(commands.get_many(keys)) or {}
	end

	-- Every `{ key, value }` whose key starts with `prefix`, optionally bounded
	-- by `opts = { from?, to?, limit?, reverse? }`.
	function store.list(prefix, opts)
		return heiko.await(commands.list(prefix, opts))
	end

	-- Full-text BM25 or regex (`opts.regex = true`) search over entries under
	-- `prefix`, returning `{ { key, value, score? }, ... }`.
	function store.search(prefix, query, opts)
		return heiko.await(commands.search(prefix, query, opts))
	end

	-- Sets `key` to `value`.
	function store.put(key, value)
		heiko.give(commands.put(key, value))
	end

	-- Deletes `key`.
	function store.delete(key)
		heiko.give(commands.delete(key))
	end

	-- Atomic compare-and-swap commit: `{ expect, put, delete }`.
	function store.commit(args)
		return heiko.await(commands.commit(args))
	end

	-- Optimistic compare-and-swap transaction over pure store mutations.
	-- `fn(tx)` receives `{ get, list, put, delete, bump }`; every read key is
	-- recorded in `expect` (by deep copy, so in-place edits never corrupt
	-- expectations) and `tx.list(prefix)` merges buffered writes/deletes.
	-- Concurrent writes retry `fn` cleanly (up to `opts.attempts`, default 8).
	-- Each read waits for its own answer, so another hook may write between
	-- two of them: what `fn` gives, an error or a value with nothing to
	-- write, counts only while every key it read still holds what it read.
	-- Otherwise `fn` saw a store that never was, and runs again.
	-- Never run external side effects (`cmd.allow`, `cmd.chats.*`, `cmd.http`,
	-- etc.) inside `fn`.
	function store.transact(fn, opts)
		local attempts = (opts and opts.attempts) or 8
		local copy = heiko.values.copy
		-- Whether every key read still holds what it read.
		local function still(expect)
			if next(expect) == nil then
				return true
			end
			return store.commit({ expect = expect })
		end
		for _ = 1, attempts do
			local expect, pending, deleted, listed_cache = {}, {}, {}, {}
			local tx = {}
			function tx.get(key)
				key = tostring(key)
				if deleted[key] then
					return nil
				end
				if pending[key] ~= nil then
					return copy(pending[key])
				end
				if expect[key] ~= nil then
					if expect[key] == json.null then
						return nil
					end
					return copy(expect[key])
				end
				local value = store.get(key)
				if value == nil then
					expect[key] = json.null
					return nil
				end
				expect[key] = copy(value)
				return value
			end
			function tx.list(prefix)
				prefix = tostring(prefix or "")
				local listed = listed_cache[prefix]
				if listed == nil then
					listed = store.list(prefix) or {}
					listed_cache[prefix] = listed
				end
				local out, seen = array({}), {}
				for _, entry in ipairs(listed) do
					local key = entry.key
					seen[key] = true
					if expect[key] == nil then
						expect[key] = copy(entry.value)
					end
					if not deleted[key] then
						if pending[key] ~= nil then
							table.insert(out, { key = key, value = copy(pending[key]) })
						else
							table.insert(out, { key = key, value = copy(entry.value) })
						end
					end
				end
				for key, value in pairs(pending) do
					if not seen[key] and not deleted[key] and string.sub(key, 1, #prefix) == prefix then
						table.insert(out, { key = key, value = copy(value) })
					end
				end
				table.sort(out, function(a, b)
					return a.key < b.key
				end)
				return out
			end
			function tx.put(key, value)
				key = tostring(key)
				deleted[key] = nil
				pending[key] = copy(value)
			end
			function tx.delete(key)
				key = tostring(key)
				pending[key] = nil
				deleted[key] = true
			end
			function tx.bump(key, by)
				key = tostring(key or "rev")
				by = by or 1
				local current = tx.get(key)
				local next_val = (type(current) == "number" and current or 0) + by
				tx.put(key, next_val)
				return next_val
			end
			local ok, results = pcall(function()
				return table.pack(fn(tx))
			end)
			if not ok then
				if still(expect) then
					error(results, 0)
				end
				continue
			end
			local has_write = next(pending) ~= nil or next(deleted) ~= nil
			if not has_write then
				if still(expect) then
					return table.unpack(results, 1, results.n)
				end
				continue
			end
			local del = array({})
			for key in pairs(deleted) do
				table.insert(del, key)
			end
			table.sort(del)
			if store.commit({ expect = expect, put = pending, delete = del }) then
				return table.unpack(results, 1, results.n)
			end
		end
		error("store transaction conflicted after " .. tostring(attempts) .. " attempts", 2)
	end

	-- Atomically adds `by` (default 1) to `key` (default `"rev"`, the count a
	-- project's pages and sidebar entry draw again on), returning the new
	-- value.
	function store.bump(key, by)
		return store.transact(function(tx)
			return tx.bump(key, by)
		end)
	end

	return store
end

local store = awaited(heiko.cmd.store)
store.app = awaited(heiko.cmd.app_store)
heiko.store = store

-- The same calls on the plugin's store in the project with the id
-- `project`: for a job, which is in no project, in a plugin whose `uses`
-- has `chats`.
function store.of(project)
	return awaited(heiko.cmd.stores(project))
end

-- The projects known to the host (`{ id, name }` each), awaited: for a job, in
-- a plugin whose `uses` has `chats`.
function store.projects()
	return heiko.await(heiko.cmd.projects())
end

end
