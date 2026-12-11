-- SQLite-backed OptMem store (`heiko.store` per project and `heiko.store.app`
-- for cross-project user memories).
--
-- Key layout inside each SQLite store:
--   `"meta"`                    -> `{ count = T, levels = { ["2"] = n2, ... }, updated = ms }`
--   `"log:<10-digit id>"`       -> `{ id, date, at, text, detail?, files?, stale?, supersedes?, superseded_by?, source, search }`
--   `"tree:<10-digit size>:<k>"`-> `{ lo, hi, text, at, model? }`
--   `"about:<repo path>"`       -> `{ id1, id2, ... }`
local heiko = require("heiko")
local render = require("render")
local safety = require("safety")
local tree = require("tree")

local M = {}

M.USER = "user:"
M.SUPERSEDED_WEIGHT = 0.5

local Scope = {}
Scope.__index = Scope

local function clean_meta(raw)
	if type(raw) ~= "table" or raw == json.null then
		return { count = 0, levels = {}, updated = nil }
	end
	local levels = {}
	if type(raw.levels) == "table" and raw.levels ~= json.null then
		for k, v in pairs(raw.levels) do
			local n = tonumber(v)
			if n and n > 0 then
				levels[tostring(k)] = math.floor(n)
			end
		end
	end
	return {
		count = math.max(0, math.floor(tonumber(raw.count) or 0)),
		levels = levels,
		updated = tonumber(raw.updated),
	}
end

local function build_search(id, date, headline, detail, files)
	local parts = { string.format("#%d %s %s", id, date or "", headline or "") }
	if detail ~= nil and detail ~= "" then
		table.insert(parts, detail)
	end
	if files ~= nil and #files > 0 then
		table.insert(parts, table.concat(files, " "))
	end
	return table.concat(parts, "\n")
end

local function normalize_files(raw_files)
	if raw_files == nil or raw_files == json.null then
		return nil, nil
	end
	if type(raw_files) ~= "table" then
		return nil, "`files` must be a list of repository file paths"
	end
	local seen, out = {}, array({})
	for _, item in ipairs(raw_files) do
		if type(item) ~= "string" then
			return nil, "`files` entries must be strings"
		end
		local why = safety.refusal(item)
		if why then
			return nil, "not stored: " .. why
		end
		local trimmed = heiko.text.trim(item)
		if trimmed ~= "" then
			if string.find(trimmed, "[\n\r]") ~= nil then
				return nil, "each file path in `files` must be a single line"
			end
			if not seen[trimmed] then
				seen[trimmed] = true
				table.insert(out, trimmed)
			end
		end
	end
	table.sort(out)
	if #out == 0 then
		return nil, nil
	end
	return out, nil
end

function M.date_of(env, now_ms)
	local now = env and env.now or nil
	if type(now) == "table" then
		local loc = now["local"]
		if type(loc) == "string" and #loc >= 10 then
			return string.sub(loc, 1, 10)
		end
		if type(now.iso) == "string" and #now.iso >= 10 then
			return string.sub(now.iso, 1, 10)
		end
	end
	local sec = math.floor((tonumber(now_ms) or 0) / 1000)
	return string.sub(rfc3339.format(sec), 1, 10)
end

-- Wraps a `StoreHandle` (`heiko.store`, `heiko.store.app`, or
-- `heiko.store.of(project)`) as a memory `Scope`.
function M.wrap(store_handle, prefix)
	if store_handle == nil then
		return nil
	end
	return setmetatable({
		store = store_handle,
		prefix = prefix or "",
	}, Scope)
end

function Scope:meta()
	return clean_meta(self.store.get("meta"))
end

function Scope:count()
	return self:meta().count
end

function Scope:get(id)
	if type(id) ~= "number" or id < 0 or id ~= math.floor(id) then
		return nil
	end
	return heiko.values.opt(self.store.get(tree.log_key(id)))
end

function Scope:tree_get(lo, hi)
	local row = heiko.values.opt(self.store.get(tree.tree_key(lo, hi)))
	if type(row) == "table" and type(row.text) == "string" and row.text ~= "" then
		return row.text, row
	end
	return nil, nil
end

-- Lists up to `limit` raw entries, newest first when `reverse ~= false`.
function Scope:entries(opts)
	opts = opts or {}
	local rows = self.store.list("log:", {
		from = opts.lo ~= nil and tree.log_key(opts.lo) or nil,
		to = opts.hi ~= nil and tree.log_key(opts.hi) or nil,
		limit = opts.limit or 500,
		reverse = opts.reverse ~= false,
	}) or {}
	local out = {}
	for _, row in ipairs(rows) do
		if type(row.value) == "table" then
			table.insert(out, row.value)
		end
	end
	return out
end

-- Appends one memory to the chronological log in an atomic SQLite CAS
-- transaction. Returns `written, nil` or `nil, why, kind`.
function Scope:note(draft, now_ms, date_str)
	local headline, bad_head = tree.check_headline(draft.text)
	if headline == nil then
		return nil, bad_head, "refused"
	end
	local head_refusal = safety.refusal(headline)
	if head_refusal then
		return nil, "not stored: " .. head_refusal, "refused"
	end

	local detail = nil
	if draft.detail ~= nil and draft.detail ~= json.null then
		if type(draft.detail) ~= "string" then
			return nil, "`detail` must be a string", "refused"
		end
		local trimmed_detail = heiko.text.trim(draft.detail)
		if trimmed_detail ~= "" then
			local detail_refusal = safety.refusal(trimmed_detail)
			if detail_refusal then
				return nil, "not stored: " .. detail_refusal, "refused"
			end
			detail = trimmed_detail
		end
	end

	local files, bad_files = normalize_files(draft.files)
	if bad_files then
		return nil, bad_files, "refused"
	end

	local supersedes = nil
	if draft.supersedes ~= nil and draft.supersedes ~= json.null then
		local s = tonumber(draft.supersedes)
		if s == nil or s ~= math.floor(s) or s < 0 then
			return nil, "`supersedes` must be a non-negative integer memory id", "refused"
		end
		supersedes = s
	end

	local redacted = 0
	local clean_head, head_redacted = safety.redact(headline)
	redacted += head_redacted
	if #clean_head > tree.ENTRY_BYTES then
		clean_head = (heiko.text.cut_bytes(clean_head, tree.ENTRY_BYTES))
	end
	local clean_detail = nil
	if detail ~= nil then
		local cd, det_redacted = safety.redact(detail)
		redacted += det_redacted
		clean_detail = cd
	end

	local date = date_str or string.sub(rfc3339.format(math.floor((now_ms or 0) / 1000)), 1, 10)
	local src_in = draft.source or { by = "agent" }
	local source = {
		by = src_in.by or "agent",
		run = src_in.run,
		model = src_in.model,
		imported = src_in.imported,
	}

	local ok, result_or_err = pcall(self.store.transact, function(tx)
		local meta = clean_meta(tx.get("meta"))
		if supersedes ~= nil and supersedes >= meta.count then
			error({
				refused = string.format(
					"cannot supersede #%s%d: scope holds %s",
					self.prefix,
					supersedes,
					heiko.count.plural(meta.count, "memory", "memories")
				),
			}, 0)
		end
		local id = meta.count
		meta.count = id + 1
		meta.updated = now_ms

		if supersedes ~= nil then
			local old_key = tree.log_key(supersedes)
			local old = tx.get(old_key)
			if type(old) == "table" then
				old.superseded_by = id
				tx.put(old_key, old)
			end
		end

		local entry = {
			id = id,
			date = date,
			at = now_ms,
			text = clean_head,
			detail = clean_detail,
			files = files,
			supersedes = supersedes,
			source = source,
			search = build_search(id, date, clean_head, clean_detail, files),
		}
		tx.put(tree.log_key(id), entry)

		if files ~= nil then
			for _, path in ipairs(files) do
				local about_key = "about:" .. path
				local ids = tx.get(about_key)
				local next_ids = array({})
				if type(ids) == "table" then
					for _, existing_id in ipairs(ids) do
						if existing_id ~= id then
							table.insert(next_ids, existing_id)
						end
					end
				end
				table.insert(next_ids, id)
				tx.put(about_key, next_ids)
			end
		end

		tx.put("meta", meta)
		return entry
	end)

	if not ok then
		if type(result_or_err) == "table" and result_or_err.refused then
			return nil, result_or_err.refused, "refused"
		end
		return nil, tostring(result_or_err), "store"
	end

	return {
		id = result_or_err.id,
		prefix = self.prefix,
		qualified_id = self.prefix .. tostring(result_or_err.id),
		date = date,
		text = clean_head,
		detail = clean_detail,
		files = files,
		supersedes = supersedes,
		redacted = redacted,
	}, nil
end

-- Computes and fetches the age-decayed `wake` cover in 2 SQLite queries
-- (`get("meta")` + `get_many(keys)`), never blocking on unmerged tail blocks.
function Scope:wake(budget)
	local meta = self:meta()
	local T = meta.count
	if T == 0 then
		return {
			count = 0,
			omitted_before = 0,
			pending = 0,
			updated = meta.updated,
			items = {},
			lines = {},
		}
	end
	local blocks, omitted_before = tree.resolved_cover(T, budget, meta.levels)
	local keys = {}
	for _, b in ipairs(blocks) do
		local lo, hi = b[1], b[2]
		if hi - lo == 1 then
			table.insert(keys, tree.log_key(lo))
		else
			table.insert(keys, tree.tree_key(lo, hi))
		end
	end
	local fetched = self.store.get_many(keys)
	local items, lines = {}, {}
	for _, b in ipairs(blocks) do
		local lo, hi = b[1], b[2]
		if hi - lo == 1 then
			local entry = fetched[tree.log_key(lo)]
			if type(entry) == "table" then
				local line = render.format_entry_line(entry, self.prefix)
				table.insert(lines, line)
				table.insert(items, {
					kind = "entry",
					lo = lo,
					hi = hi,
					id = tostring(lo),
					entry = entry,
					line = line,
				})
			end
		else
			local row = fetched[tree.tree_key(lo, hi)]
			local summary = type(row) == "table" and row.text or nil
			local line = render.format_block_line(lo, hi, summary, self.prefix)
			table.insert(lines, line)
			table.insert(items, {
				kind = "block",
				lo = lo,
				hi = hi,
				id = tree.format_id(lo, hi),
				text = summary or "not compressed yet",
				at = type(row) == "table" and row.at or nil,
				model = type(row) == "table" and row.model or nil,
				line = line,
			})
		end
	end
	return {
		count = T,
		omitted_before = omitted_before,
		pending = tree.pending_count(T, meta.levels),
		updated = meta.updated,
		items = items,
		lines = lines,
	}
end

-- Opens either a single entry (`"42"`) into its full detail card or a summary
-- block (`"16-31"`) into its two halves (down to raw lines).
function Scope:zoom(target_str)
	local lo, hi = tree.parse_target(target_str, false)
	if lo == nil then
		return nil, hi
	end
	local meta = self:meta()
	local T = meta.count
	if lo >= T then
		return nil,
			string.format(
				"#%s%s is beyond the memory: scope holds %s",
				self.prefix,
				tree.format_id(lo, hi),
				heiko.count.plural(T, "memory", "memories")
			)
	end
	if hi - lo == 1 then
		local entry = self:get(lo)
		if entry == nil then
			return nil, string.format("memory #%s%d is missing", self.prefix, lo)
		end
		local text = render.render_entry(entry, self.prefix)
		return {
			kind = "entry",
			id = self.prefix .. tostring(lo),
			lo = lo,
			hi = hi,
			text = text,
			entry = entry,
		}, nil
	end

	local mid = (lo + hi) // 2
	local halves = { { lo, mid }, { mid, hi } }
	local keys = {}
	for _, h in ipairs(halves) do
		local a, b = h[1], h[2]
		if a < T then
			if b - a == 1 then
				table.insert(keys, tree.log_key(a))
			else
				table.insert(keys, tree.tree_key(a, b))
			end
		end
	end
	local fetched = self.store.get_many(keys)
	local lines, children = {}, {}
	for _, h in ipairs(halves) do
		local a, b = h[1], h[2]
		if a < T then
			if b - a == 1 then
				local entry = fetched[tree.log_key(a)]
				if type(entry) == "table" then
					local line = render.format_entry_line(entry, self.prefix)
					table.insert(lines, line)
					table.insert(children, { id = self.prefix .. tostring(a), lo = a, hi = b, entry = entry, line = line })
				end
			else
				local row = fetched[tree.tree_key(a, b)]
				local summary = (type(row) == "table" and tree.is_settled(meta.levels, a, b)) and row.text or nil
				local line = render.format_block_line(a, b, summary, self.prefix)
				table.insert(lines, line)
				table.insert(children, {
					id = self.prefix .. tree.format_id(a, b),
					lo = a,
					hi = b,
					summary = summary,
					line = line,
				})
			end
		end
	end
	return {
		kind = "block",
		id = self.prefix .. tree.format_id(lo, hi),
		lo = lo,
		hi = hi,
		children = children,
		text = table.concat(lines, "\n"),
	}, nil
end

local function best_detail_snippet(detail, query, regex_mode)
	if type(detail) ~= "string" or detail == "" then
		return nil
	end
	if regex_mode then
		local pat = "(?i)(?:" .. query .. ")"
		for _, line in ipairs(heiko.text.lines(detail)) do
			local trimmed = heiko.text.trim(line)
			if trimmed ~= "" then
				local ok, matched = pcall(regex.is_match, pat, trimmed)
				if ok and matched then
					return heiko.text.cut(trimmed, 200)
				end
			end
		end
		return nil
	end
	local q_terms = {}
	for _, w in ipairs(unicode.words(unicode.lowercase(query))) do
		q_terms[w] = true
	end
	local best, most = nil, 0
	for _, line in ipairs(heiko.text.lines(detail)) do
		local trimmed = heiko.text.trim(line)
		if trimmed ~= "" then
			local held = 0
			for _, w in ipairs(unicode.words(unicode.lowercase(trimmed))) do
				if q_terms[w] then
					held += 1
				end
			end
			if held > most then
				best, most = trimmed, held
			end
		end
	end
	return best and heiko.text.cut(best, 200) or nil
end

-- Searches all raw memories in this scope via SQLite FTS5 BM25 or streaming
-- case-insensitive regex (`opts.regex = true`).
function Scope:recall(query, opts)
	opts = opts or {}
	local regex_mode = opts.regex == true
	local limit = math.clamp(math.floor(tonumber(opts.limit) or 12), 1, 100)
	local fetch = math.min(limit * 2, 200)
	local ok, rows = pcall(self.store.search, "log:", query, {
		regex = regex_mode,
		limit = fetch,
	})
	if not ok then
		return nil, tostring(rows)
	end
	local hits = {}
	for _, row in ipairs(rows or {}) do
		local entry = row.value
		if type(entry) == "table" and type(entry.id) == "number" then
			local score = tonumber(row.score) or 1.0
			if not regex_mode and entry.superseded_by ~= nil then
				score *= M.SUPERSEDED_WEIGHT
			end
			table.insert(hits, {
				id = self.prefix .. tostring(entry.id),
				prefix = self.prefix,
				entry = entry,
				score = score,
				snippet = best_detail_snippet(entry.detail, query, regex_mode),
			})
		end
	end
	if not regex_mode then
		table.sort(hits, function(a, b)
			if a.score ~= b.score then
				return a.score > b.score
			end
			return a.entry.id > b.entry.id
		end)
	end
	local total = #hits
	while #hits > limit do
		table.remove(hits)
	end
	return hits, nil, total
end

-- Drops summary block `<lo>-<hi>` and every ancestor block built from it,
-- leaving raw `log:` entries untouched so background `nap` rebuilds them.
function Scope:forget(target_str)
	local lo, hi = tree.parse_target(target_str, true)
	if lo == nil then
		return nil, hi
	end
	local dropped = self.store.transact(function(tx)
		local meta = clean_meta(tx.get("meta"))
		local T = meta.count
		local gone = {}
		local size = hi - lo
		while size <= T do
			local k = lo // size
			local key_level = tostring(size)
			local have = tonumber(meta.levels[key_level]) or 0
			if have > k then
				for idx = k, have - 1 do
					local b_lo, b_hi = idx * size, (idx + 1) * size
					table.insert(gone, { b_lo, b_hi })
					tx.delete(tree.tree_key(b_lo, b_hi))
				end
				if k == 0 then
					meta.levels[key_level] = nil
				else
					meta.levels[key_level] = k
				end
			end
			size *= 2
		end
		if #gone > 0 then
			tx.put("meta", meta)
		end
		return gone
	end)
	if #dropped == 0 then
		return nil, string.format("no summary built at #%s%s", self.prefix, tree.format_id(lo, hi))
	end
	return dropped, nil
end

-- Marks active entries tracking any path in `paths` (written at or before
-- `written_by`) as `stale = why`. Zero full-table scans via `"about:<path>"`.
function Scope:mark_stale(paths, why, written_by, now_ms)
	if paths == nil or #paths == 0 then
		return {}
	end
	local about_keys = {}
	for _, p in ipairs(paths) do
		if type(p) == "string" and p ~= "" then
			table.insert(about_keys, "about:" .. p)
		end
	end
	if #about_keys == 0 then
		return {}
	end
	local found_about = self.store.get_many(about_keys)
	local candidate_ids, seen = {}, {}
	for _, list in pairs(found_about) do
		if type(list) == "table" then
			for _, id in ipairs(list) do
				if type(id) == "number" and not seen[id] then
					seen[id] = true
					table.insert(candidate_ids, id)
				end
			end
		end
	end
	if #candidate_ids == 0 then
		return {}
	end
	table.sort(candidate_ids)

	return self.store.transact(function(tx)
		local marked = {}
		for _, id in ipairs(candidate_ids) do
			local key = tree.log_key(id)
			local entry = tx.get(key)
			if
				type(entry) == "table"
				and entry.superseded_by == nil
				and entry.stale == nil
				and (tonumber(entry.at) or 0) <= written_by
			then
				entry.stale = why
				tx.put(key, entry)
				table.insert(marked, self.prefix .. tostring(id))
			end
		end
		if #marked > 0 then
			local meta = clean_meta(tx.get("meta"))
			meta.updated = now_ms
			tx.put("meta", meta)
		end
		return marked
	end)
end

local function normalize_summary_reply(raw)
	if type(raw) ~= "string" then
		return nil
	end
	local line = heiko.text.one_line(raw)
	-- Strip accidental `#lo-hi ` or `#id ` echo if the model repeated the label.
	line = string.gsub(line, "^#[%d%-]+%s+", "")
	line = heiko.text.trim(line)
	if line == "" then
		return nil
	end
	if safety.refusal(line) ~= nil then
		return nil
	end
	line = (safety.redact(line))
	return line
end

-- Runs one parallel batch of pending background tree compressions (`nap`s) at
-- the lowest unfinished level using `infer_all_fn` (`heiko.infer_all`).
-- Returns the number of summary blocks newly settled.
function Scope:nap_batch(infer_all_fn, writer, max_batch, now_ms)
	local meta = self:meta()
	local size, blocks = tree.pending_level(meta.count, meta.levels, max_batch or tree.NAP_BATCH)
	if size == nil or #blocks == 0 then
		return 0
	end

	local prepared = {}
	if size <= tree.RAW_MAX then
		local first_lo = blocks[1][1]
		local last_hi = blocks[#blocks][2]
		local rows = self.store.list("log:", {
			from = tree.log_key(first_lo),
			to = tree.log_key(last_hi),
			limit = (last_hi - first_lo) + 4,
		}) or {}
		local by_id = {}
		for _, row in ipairs(rows) do
			if type(row.value) == "table" and type(row.value.id) == "number" then
				by_id[row.value.id] = row.value
			end
		end
		for _, b in ipairs(blocks) do
			local lo, hi = b[1], b[2]
			local lines = {}
			local complete = true
			for id = lo, hi - 1 do
				local e = by_id[id]
				if e == nil then
					complete = false
					break
				end
				local sup = e.superseded_by ~= nil and string.format(" (superseded by #%d)", e.superseded_by) or ""
				table.insert(lines, string.format("  #%d %s %s%s", id, e.date or "", e.text or "", sup))
			end
			if not complete then
				break
			end
			table.insert(prepared, { lo = lo, hi = hi, lines = lines })
		end
	else
		local child_keys = {}
		for _, b in ipairs(blocks) do
			local lo, hi = b[1], b[2]
			local mid = (lo + hi) // 2
			table.insert(child_keys, tree.tree_key(lo, mid))
			table.insert(child_keys, tree.tree_key(mid, hi))
		end
		local children = self.store.get_many(child_keys)
		for _, b in ipairs(blocks) do
			local lo, hi = b[1], b[2]
			local mid = (lo + hi) // 2
			local left = children[tree.tree_key(lo, mid)]
			local right = children[tree.tree_key(mid, hi)]
			if type(left) ~= "table" or type(left.text) ~= "string" or left.text == "" then
				-- Corrupt/missing child summary: drop from `left` up so next tick rebuilds it.
				self:forget(tree.format_id(lo, mid))
				break
			end
			if type(right) ~= "table" or type(right.text) ~= "string" or right.text == "" then
				self:forget(tree.format_id(mid, hi))
				break
			end
			table.insert(prepared, {
				lo = lo,
				hi = hi,
				lines = {
					string.format("  #%d-%d %s", lo, mid - 1, left.text),
					string.format("  #%d-%d %s", mid, hi - 1, right.text),
				},
			})
		end
	end

	if #prepared == 0 then
		return 0
	end

	local model_id = writer and writer.model or nil
	local effort = writer and writer.effort or nil
	local requests = {}
	for i, item in ipairs(prepared) do
		item.task = render.nap_task(item.lo, item.hi, item.lines)
		requests[i] = {
			task = item.task,
			context = json.null,
			instructions = render.NAP_INSTRUCTIONS,
			model = model_id,
			effort = effort,
		}
	end

	local answers = infer_all_fn(requests)
	local summaries = {}
	local retries, retry_indices = {}, {}
	for i, ans in ipairs(answers or {}) do
		if ans and ans.ok then
			local cleaned = normalize_summary_reply(ans.value)
			if cleaned ~= nil then
				if #cleaned <= tree.ENTRY_BYTES then
					summaries[i] = cleaned
				else
					local cut = (heiko.text.cut_bytes(cleaned, tree.ENTRY_BYTES))
					summaries[i] = cut
					table.insert(retry_indices, i)
					table.insert(retries, {
						messages = {
							{ role = "user", text = prepared[i].task },
							{ role = "assistant", text = cleaned },
						},
						task = string.format(
							"That line is %d bytes (limit %d). It cuts off here:\n%s\nRewrite the whole summary into one line of at most %d UTF-8 bytes.",
							#cleaned,
							tree.ENTRY_BYTES,
							cut,
							tree.ENTRY_BYTES
						),
						context = json.null,
						instructions = render.NAP_INSTRUCTIONS,
						model = model_id,
						effort = effort,
					})
				end
			end
		end
	end

	if #retries > 0 then
		local retried = infer_all_fn(retries)
		for j, ans in ipairs(retried or {}) do
			local idx = retry_indices[j]
			if ans and ans.ok then
				local cleaned = normalize_summary_reply(ans.value)
				if cleaned ~= nil then
					if #cleaned <= tree.ENTRY_BYTES then
						summaries[idx] = cleaned
					else
						summaries[idx] = (heiko.text.cut_bytes(cleaned, tree.ENTRY_BYTES))
					end
				end
			end
		end
	end

	-- Commit the contiguous prefix of succeeded blocks so level files/keys remain dense.
	local contiguous = {}
	for i, item in ipairs(prepared) do
		if summaries[i] == nil then
			break
		end
		table.insert(contiguous, { lo = item.lo, hi = item.hi, text = summaries[i] })
	end
	if #contiguous == 0 then
		return 0
	end

	local expected_have = contiguous[1].lo // size
	return self.store.transact(function(tx)
		local fresh_meta = clean_meta(tx.get("meta"))
		local key_level = tostring(size)
		local current_have = tonumber(fresh_meta.levels[key_level]) or 0
		local saved = 0
		for _, item in ipairs(contiguous) do
			local k = item.lo // size
			if k == current_have and k >= expected_have then
				tx.put(tree.tree_key(item.lo, item.hi), {
					lo = item.lo,
					hi = item.hi,
					text = item.text,
					at = now_ms,
					model = model_id,
				})
				current_have += 1
				saved += 1
			elseif k >= current_have then
				break
			end
		end
		if saved > 0 then
			fresh_meta.levels[key_level] = current_have
			tx.put("meta", fresh_meta)
		end
		return saved
	end)
end

-- Inspects a block `<lo>-<hi>` for the UI: returns `{ id, lo, hi, text, model,
-- at, children, entries }`.
function Scope:block_detail(lo, hi)
	local summary, row = self:tree_get(lo, hi)
	local zoomed = self:zoom(tree.format_id(lo, hi))
	local entries = self:entries({ lo = lo, hi = hi, limit = 200, reverse = false })
	return {
		id = tree.format_id(lo, hi),
		lo = lo,
		hi = hi,
		text = summary or "Merging in background…",
		settled = summary ~= nil,
		model = row and row.model or nil,
		at = row and row.at or nil,
		children = zoomed and zoomed.children or {},
		entries = entries,
	}
end

-- Active scopes for a hook's `env`: `{ project = Scope?, user = Scope }`.
function M.scopes(env)
	local has_project = env ~= nil
		and type(env.project) == "table"
		and env.project ~= json.null
		and type(env.project.id) == "string"
		and env.project.id ~= ""
	return {
		project = has_project and M.wrap(heiko.store, "") or nil,
		user = M.wrap(heiko.store.app, M.USER),
	}
end

-- Scopes for background `jobs`, addressing a specific `project_id` via `heiko.store.of`.
function M.project_scope(project_id)
	if type(project_id) ~= "string" or project_id == "" then
		return nil
	end
	return M.wrap(heiko.store.of(project_id), "")
end

function M.user_scope()
	return M.wrap(heiko.store.app, M.USER)
end

-- Resolves `(scope_arg, id_str)` against `scopes`:
-- - `id_str` starting with `"user:"` or `"#user:"` always selects `scopes.user`
-- - `scope_arg == "user"` selects `scopes.user`
-- - otherwise selects `scopes.project` (falling back to `scopes.user` only when
--   outside any project and `scope_arg` was nil).
function M.resolve(scopes, raw_id, scope_arg)
	local id = type(raw_id) == "string" and heiko.text.trim(raw_id) or ""
	if string.sub(id, 1, 1) == "#" then
		id = string.sub(id, 2)
	end
	if heiko.text.starts_with(id, M.USER) then
		if scopes.user == nil then
			return nil, nil, "user memory store is unavailable"
		end
		return scopes.user, string.sub(id, #M.USER + 1), nil
	end
	if scope_arg == "user" then
		if scopes.user == nil then
			return nil, nil, "user memory store is unavailable"
		end
		return scopes.user, id, nil
	end
	if scope_arg ~= nil and scope_arg ~= "project" and scope_arg ~= "repository" then
		return nil, nil, string.format("%q is not a valid scope: use `project` or `user`", tostring(scope_arg))
	end
	if scopes.project == nil then
		if scope_arg == nil and scopes.user ~= nil then
			return scopes.user, id, nil
		end
		return nil, nil, "this run is not inside a project; pass `scope = \"user\"`"
	end
	return scopes.project, id, nil
end

-- Multi-scope `recall` across `project` and `user` (or one when `scope_arg` is set).
function M.recall_all(scopes, query, opts)
	opts = opts or {}
	local limit = math.clamp(math.floor(tonumber(opts.limit) or 12), 1, 100)
	local scope_arg = opts.scope
	local targets = {}
	if scope_arg == "user" then
		if scopes.user then
			table.insert(targets, scopes.user)
		end
	elseif scope_arg == "project" or scope_arg == "repository" then
		if scopes.project == nil then
			return nil, "this run is not inside a project; pass `scope = \"user\"`"
		end
		table.insert(targets, scopes.project)
	elseif scope_arg ~= nil then
		return nil, string.format("%q is not a valid scope: use `project` or `user`", tostring(scope_arg))
	else
		if scopes.project then
			table.insert(targets, scopes.project)
		end
		if scopes.user then
			table.insert(targets, scopes.user)
		end
	end

	local all_hits = {}
	local total = 0
	for _, sc in ipairs(targets) do
		local hits, err, sc_total = sc:recall(query, { regex = opts.regex, limit = limit })
		if hits == nil then
			return nil, err
		end
		total += (sc_total or #hits)
		for _, h in ipairs(hits) do
			table.insert(all_hits, h)
		end
	end
	if not opts.regex and #targets > 1 then
		table.sort(all_hits, function(a, b)
			if a.score ~= b.score then
				return a.score > b.score
			end
			if a.prefix ~= b.prefix then
				return a.prefix < b.prefix
			end
			return a.entry.id > b.entry.id
		end)
	end
	while #all_hits > limit do
		table.remove(all_hits)
	end
	return all_hits, nil, total
end

return M
