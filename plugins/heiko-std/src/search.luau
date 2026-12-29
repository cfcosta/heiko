-- `heiko.search`: the plugin's full-text BM25 search index (backed by Tantivy,
-- ADR 0056). Writes (`upsert`, `delete`, `clear`, `reindex`) are given and
-- committed together when the step ends, before the next `query`. Only a hook
-- may call these, in a plugin whose `uses` has `search`.

return function(heiko)
local function with_namespace(opts, ns)
	if ns == nil then
		return opts
	end
	if type(opts) == "string" then
		return { namespace = opts }
	end
	local merged = {}
	if type(opts) == "table" then
		for k, v in pairs(opts) do
			merged[k] = v
		end
	end
	if merged.namespace == nil then
		merged.namespace = ns
	end
	return merged
end

local function make_handle(commands, default_ns)
	local handle = {}

	-- Indexes or replaces document `id` with `fields` (a string or table of
	-- field names to strings, numbers, booleans, or string lists).
	function handle.upsert(id, fields, opts)
		heiko.give(commands.upsert(id, fields, with_namespace(opts, default_ns)))
	end

	-- Removes document `id` from the index.
	function handle.delete(id, opts)
		heiko.give(commands.delete(id, with_namespace(opts, default_ns)))
	end

	-- Clears the namespace (`opts` or `opts.namespace`), or the entire index
	-- when no namespace is active.
	function handle.clear(opts)
		heiko.give(commands.clear(with_namespace(opts, default_ns)))
	end

	-- Replaces all documents (in the active namespace, or the whole index)
	-- with `docs = { { id = string, fields = string | table }, ... }`.
	function handle.reindex(docs, opts)
		heiko.give(commands.reindex(docs, with_namespace(opts, default_ns)))
	end

	-- Runs a BM25 full-text search, returning `{ { id, score, snippet? }, ... }`.
	-- `opts` may specify `{ limit?, fields?, namespace?, filter? }`.
	function handle.query(text, opts)
		return heiko.await(commands.query(text, with_namespace(opts, default_ns))) or array({})
	end

	-- Search an immutable view. Rebuild only on a miss, from the exact
	-- revision the caller read. The mutable index is never written.
	function handle.query_at(revision, build, text, opts)
		local options = with_namespace(opts, default_ns)
		local hits = heiko.await(commands.query(text, options, { revision = revision }))
		if hits ~= nil then return hits end
		return heiko.await(commands.query(text, options, { revision = revision, docs = array(build()) }))
	end

	-- Returns a handle scoped to `name`, isolating upserts, deletes, clears,
	-- reindexes, and queries inside that namespace.
	function handle.namespace(name)
		return make_handle(commands, tostring(name))
	end

	return handle
end

local search = make_handle(heiko.cmd.search, nil)
search.app = make_handle(heiko.cmd.app_search, nil)
heiko.search = search

-- Jobs with `uses.search` and `uses.owner_stores` can select an owner's index.
function search.of(owner)
	return make_handle(heiko.cmd.searches(owner), nil)
end

end
