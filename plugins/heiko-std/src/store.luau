-- `heiko.store`: the plugin's store in the repository, awaited (ADR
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

	-- Every `{ key, value }` whose key starts with `prefix`, in the keys'
	-- order.
	function store.list(prefix)
		return heiko.await(commands.list(prefix))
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
	-- `fn(tx)` receives `{ get, list, put, delete }`; every `tx.get(key)` is
	-- recorded in `expect` so concurrent writes retry `fn` cleanly (up to
	-- `opts.attempts`, default 8). Never run external side effects (`cmd.allow`,
	-- `cmd.chats.*`, `cmd.http`, etc.) inside `fn`.
	function store.transact(fn, opts)
		local attempts = (opts and opts.attempts) or 8
		for _ = 1, attempts do
			local expect, pending, deleted = {}, {}, {}
			local tx = {}
			function tx.get(key)
				if deleted[key] then
					return nil
				end
				if pending[key] ~= nil then
					return pending[key]
				end
				local value = store.get(key)
				if expect[key] == nil then
					expect[key] = value == nil and json.null or value
				end
				return value
			end
			function tx.list(prefix)
				return store.list(prefix)
			end
			function tx.put(key, value)
				deleted[key] = nil
				pending[key] = value
			end
			function tx.delete(key)
				pending[key] = nil
				deleted[key] = true
			end
			local results = table.pack(fn(tx))
			local has_write = next(pending) ~= nil or next(deleted) ~= nil
			if not has_write then
				return table.unpack(results, 1, results.n)
			end
			local del = array({})
			for key in pairs(deleted) do
				table.insert(del, key)
			end
			if store.commit({ expect = expect, put = pending, delete = del }) then
				return table.unpack(results, 1, results.n)
			end
		end
		error("store transaction conflicted after " .. tostring(attempts) .. " attempts", 2)
	end

	-- Atomically adds `by` (default 1) to `key` (default `"rev"`, the count a
	-- repository's pages and sidebar entry draw again on), returning the new
	-- value.
	function store.bump(key, by)
		key = key or "rev"
		by = by or 1
		return store.transact(function(tx)
			local next_val = (tx.get(key) or 0) + by
			tx.put(key, next_val)
			return next_val
		end)
	end

	return store
end

local store = awaited(heiko.cmd.store)
heiko.store = store

-- The same calls on the plugin's store in the repository `repo`: for a
-- job, which is in no repository, in a plugin whose `uses` has `chats`.
function store.of(repo)
	return awaited(heiko.cmd.stores(repo))
end

end
