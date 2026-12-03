-- One scope's memory: its notes and the index that finds them, kept in
-- step. Every write goes through here, so every write is checked
-- (`safety`), indexed, and answered with the notes nearest to it, for
-- the agent to link or supersede instead of repeating.
--
-- What the rest of the plugin, its imports too, use:
--
--   memory.open(files, dir)            a scope: the notes in `dir`, read
--                                      through `files` (`host.files`)
--   memory.scopes(env, files?)         the hook's scopes: its project's
--                                      repositories', the home first,
--                                      and the user's
--   memory.locate(scopes, id)          the repository an id names
--   memory.search(scopes, query, limit)
--                                      hits across the scopes: another
--                                      repository's ids `@<name>:<id>`,
--                                      the user's `user:<id>`
--   scope:write(draft, now)            writes `draft` to the scope:
--                                      `written`, or nil, why and `kind`
--                                      ("refused" or "store")
--   scope:attempt(id, attempt, now)    records an attempt on a gotcha or
--                                      a case: appends it, or settles
--                                      the untested one `attempt.settles`
--                                      numbers
--   scope:link(from, to, type, why, now), scope:search(query, budget),
--   scope:read(id), scope:mark_stale(paths, why, written_by, now),
--   scope:index_note(), scope.notes (the store)
--   memory.note                        the note module: parse, render,
--                                      validate, slug, is_id, all_links
--
-- A draft is `{ type, title, description, body, tags, links, id?,
-- supersedes?, source }`, `links` each `{ to, type, why? }` and
-- `source` `{ by, run?, turn?, commit?, model?, files, imported? }`. A
-- write keeps the attempts of the note it updates, and of the one it
-- supersedes when both keep attempts, so a rewrite never loses what was
-- tried; attempts are added with `scope:attempt`. What a write
-- answers is `{ id, action ("created", "updated" or "superseded"),
-- superseded (the id it replaced), redacted (how many secrets went),
-- nearest (up to three hits, itself left out) }`.
local bm25 = require("bm25")
local note = require("note")
local recall = require("recall")
local safety = require("safety")
local store = require("store")
local text = require("text")

local M = {}

M.note = note

-- The id of a scope's index note: the map loaded into every run.
M.INDEX_ID = "index"

-- The index note's size limit, in characters: about 2,000 tokens.
M.INDEX_BUDGET = 8000

-- How many near notes a write reports.
M.NEAREST = 3

-- The prefix of ids from the user's scope.
M.USER = "user:"

-- Where the plugin keeps notes, in its own folders: each repository's,
-- and the user's across projects.
M.FOLDER = "heiko-memory"

local Memory = {}
Memory.__index = Memory

-- Per-(files, dir) cache keyed by directory fingerprint so repeated hook
-- invocations (start, tool calls, edit stale checks) do not re-read every
-- note and rebuild BM25 when nothing on disk changed.
local open_cache = setmetatable({}, { __mode = "k" })

local function collect_about_paths(notes)
	local paths = {}
	for _, n in ipairs(notes:list()) do
		for _, path in ipairs(n.source and n.source.files or {}) do
			paths[path] = true
		end
		for _, link in ipairs(note.all_links(n)) do
			if link.type == "about" then
				paths[link.to] = true
			end
		end
	end
	return paths
end

local function invalidate_cache(self)
	local by_dir = open_cache[self.files]
	if by_dir then
		by_dir[self.dir] = nil
	end
end

-- Reads the notes in `dir` and indexes them all: the index is derived,
-- and cached by directory fingerprint while files are unchanged.
function M.open(files, dir)
	local fp = store.fingerprint(files, dir)
	if fp ~= nil then
		local by_dir = open_cache[files]
		local cached = by_dir and by_dir[dir]
		if cached and cached.fingerprint == fp then
			return cached.scope
		end
	end
	local notes = store.open(files, dir)
	local index = bm25.new()
	for _, n in ipairs(notes:list()) do
		index:upsert(n.id, bm25.index_text(n))
	end
	local scope = setmetatable({
		notes = notes,
		index = index,
		dir = dir,
		files = files,
		about_paths = collect_about_paths(notes),
	}, Memory)
	if fp ~= nil then
		local by_dir = open_cache[files]
		if by_dir == nil then
			by_dir = {}
			open_cache[files] = by_dir
		end
		by_dir[dir] = { fingerprint = fp, scope = scope }
	end
	return scope
end

-- The scope's index note, when one was written.
function Memory:index_note()
	return self.notes:get(M.INDEX_ID)
end

local function refused(why)
	return nil, why, "refused"
end

-- What a failed store operation answers.
local function failed(err)
	if err.kind == "note" then
		return nil, err.message, "refused"
	end
	return nil, err.message, "store"
end

-- Checks, redacts and stores `draft`, then indexes it.
function Memory:write(draft, now)
	local tags = draft.tags or {}
	local links = draft.links or {}
	local checked = { draft.title, draft.description, draft.body }
	for _, tag in ipairs(tags) do
		table.insert(checked, tag)
	end
	for _, link in ipairs(links) do
		if link.why ~= nil then
			table.insert(checked, link.why)
		end
	end
	for _, s in ipairs(checked) do
		local why = safety.refusal(s)
		if why then
			return refused("not stored: " .. why)
		end
	end
	local redacted = 0
	local function clean(s)
		local out, count = safety.redact(s)
		redacted += count
		return out
	end
	local title, description, body = clean(draft.title), clean(draft.description), clean(draft.body)
	local clean_tags = {}
	for _, tag in ipairs(tags) do
		table.insert(clean_tags, clean(tag))
	end
	local clean_links = {}
	for _, link in ipairs(links) do
		table.insert(clean_links, { to = link.to, type = link.type, why = link.why ~= nil and clean(link.why) or nil })
	end

	local kind = draft.type
	local named = draft.id ~= nil
	local target = draft.id
	if target == nil then
		target = kind == "index" and M.INDEX_ID or note.slug(title)
	end
	-- A replacement often keeps the old title; it takes the next free id.
	if draft.supersedes ~= nil and not named then
		local base = target
		local n = 2
		while self.notes:get(target) do
			target = string.sub(base, 1, math.min(#base, 60)) .. "-" .. n
			n += 1
		end
	end
	if not note.is_id(target) then
		return refused(store.quoted(target) .. " is not a note id: use a-z, 0-9 and -")
	end
	if (kind == "index") ~= (target == M.INDEX_ID) then
		return refused('the index note is the only note of type index, and is called "' .. M.INDEX_ID .. '"')
	end
	if kind == "index" and text.length(body) > M.INDEX_BUDGET then
		return refused(
			"the index note would be "
				.. text.length(body)
				.. " characters, over its "
				.. M.INDEX_BUDGET
				.. "; rewrite it shorter: one line per note or group"
		)
	end

	local existing = self.notes:get(target)
	local replaced = draft.supersedes ~= nil and self.notes:get(draft.supersedes) or nil
	-- A title that lands on another note's id never overwrites it: the
	-- agent names the note it means to change. The index note has one
	-- id, so it is always meant.
	if existing and not named and draft.supersedes == nil and kind ~= "index" then
		local q = store.quoted(target)
		return refused(
			"a note called " .. q .. " exists; pass id " .. q .. " to update it, supersedes " .. q .. " to replace it, or a different title"
		)
	end
	local written = {
		id = target,
		title = title,
		description = description,
		type = kind,
		tags = clean_tags,
		created = existing and existing.created or now,
		updated = now,
		valid_from = existing and existing.valid_from or now,
		source = draft.source or note.source("agent"),
		links = clean_links,
		body = body,
	}
	if note.keeps_attempts(kind) then
		local before = existing or replaced
		if before and before.attempts and note.keeps_attempts(before.type) then
			written.attempts = note.copy(before).attempts
		end
	end
	written.source.files = written.source.files or {}
	local action, ok, err
	if draft.supersedes ~= nil then
		ok, err = self.notes:supersede(draft.supersedes, note.copy(written), now)
		action = "superseded"
	elseif existing then
		ok, err = self.notes:update(note.copy(written))
		action = "updated"
	else
		ok, err = self.notes:create(note.copy(written))
		action = "created"
	end
	if not ok then
		return failed(err)
	end
	local stored = self.notes:get(target)
	self.index:upsert(target, bm25.index_text(stored))
	if draft.supersedes ~= nil then
		local old = self.notes:get(draft.supersedes)
		if old then
			self.index:upsert(old.id, bm25.index_text(old))
		end
	end
	self.about_paths = collect_about_paths(self.notes)
	invalidate_cache(self)
	local nearest = {}
	for _, hit in ipairs(recall.recall(self.notes, self.index, stored.title .. " " .. stored.description, M.NEAREST + 1)) do
		if hit.id ~= target and #nearest < M.NEAREST then
			table.insert(nearest, hit)
		end
	end
	return {
		id = target,
		action = action,
		superseded = draft.supersedes,
		redacted = redacted,
		nearest = nearest,
	}
end

-- Links `from` to `to`, typed. The target may be a note not written
-- yet; for `about`, it is a path.
function Memory:link(from, to, kind, why, now)
	local n = self.notes:get(from)
	if n == nil then
		return refused("no note is called " .. store.quoted(from))
	end
	if why ~= nil then
		local refusal = safety.refusal(why)
		if refusal then
			return refused("not stored: " .. refusal)
		end
		why = (safety.redact(why))
	end
	if kind ~= "about" and not note.is_id(to) then
		return refused(store.quoted(to) .. " is not a note id")
	end
	n = note.copy(n)
	local kept = {}
	for _, link in ipairs(n.links) do
		if link.to ~= to then
			table.insert(kept, link)
		end
	end
	table.insert(kept, { to = to, type = kind, why = why })
	n.links = kept
	n.updated = now
	local ok, err = self.notes:update(n)
	if not ok then
		return failed(err)
	end
	if kind == "about" then
		self.about_paths[to] = true
	end
	invalidate_cache(self)
	return true
end

-- Records `attempt`, `{ what, outcome, evidence?, run?, model?,
-- settles? }`, on the gotcha or case `id`: appended, or, with `settles`,
-- the outcome and evidence given to that untested attempt (1 is the
-- first). Answers the attempt's number.
function Memory:attempt(id, attempt, now)
	local n = self.notes:get(id)
	if n == nil then
		return refused("no note is called " .. store.quoted(id))
	end
	if not note.keeps_attempts(n.type) then
		return refused("only a gotcha or a case keeps attempts; " .. store.quoted(id) .. " is a " .. n.type)
	end
	if not note.is_outcome(attempt.outcome) then
		return refused(string.format("%q is not an outcome: worked, failed or untested", tostring(attempt.outcome)))
	end
	for _, s in ipairs({ attempt.what or "", attempt.evidence or "" }) do
		local why = safety.refusal(s)
		if why then
			return refused("not stored: " .. why)
		end
	end
	local what = attempt.what and (safety.redact(attempt.what)) or nil
	local evidence = attempt.evidence and (safety.redact(attempt.evidence)) or nil
	n = note.copy(n)
	n.attempts = n.attempts or {}
	local number
	if attempt.settles ~= nil then
		local earlier = n.attempts[attempt.settles]
		if earlier == nil then
			return refused(store.quoted(id) .. " has no attempt " .. tostring(attempt.settles))
		end
		if earlier.outcome ~= "untested" then
			return refused("attempt " .. attempt.settles .. " already " .. earlier.outcome .. "; record a new attempt instead")
		end
		earlier.outcome = attempt.outcome
		earlier.evidence = evidence or earlier.evidence
		number = attempt.settles
	else
		table.insert(n.attempts, {
			at = now,
			what = what,
			outcome = attempt.outcome,
			evidence = evidence,
			run = attempt.run,
			model = attempt.model,
		})
		number = #n.attempts
	end
	n.updated = now
	local ok, err = self.notes:update(n)
	if not ok then
		return failed(err)
	end
	self.index:upsert(id, bm25.index_text(self.notes:get(id)))
	invalidate_cache(self)
	return number
end

-- Up to `budget` hits for `query` (optionally dropping seeds below `min_score`).
function Memory:search(query, budget, min_score)
	return recall.recall(self.notes, self.index, query, budget, min_score)
end

-- A note, with the links into it: `{ note, backlinks }`, or nil.
function Memory:read(id)
	local n = self.notes:get(id)
	if n == nil then
		return nil
	end
	return { note = n, backlinks = self.notes:backlinks(id) }
end

-- Marks the notes about any of `paths`, last written at or before
-- `written_by`, as possibly stale.
function Memory:mark_stale(paths, why, written_by, now)
	local any_match = false
	for _, path in ipairs(paths) do
		if self.about_paths[path] then
			any_match = true
			break
		end
	end
	if not any_match then
		return {}
	end
	local marked, err = self.notes:mark_stale(paths, why, written_by, now)
	if marked == nil then
		return nil, err.message
	end
	-- What a mark changed is searched as written now.
	for _, id in ipairs(marked) do
		self.index:upsert(id, bm25.index_text(self.notes:get(id)))
	end
	if #marked > 0 then
		invalidate_cache(self)
	end
	return marked
end

-- The folders `uses.files` names the scopes by: the home repository's,
-- and the user's.
M.REPOSITORY = "repository/" .. M.FOLDER
M.DATA = "data/" .. M.FOLDER

-- What an id of a note of another repository of the project starts
-- with: `@<repository>:<id>`. A bare id is the home repository's, and
-- `user:<id>` the user's, so no repository's name reads as either.
function M.qualifier(name)
	return "@" .. name .. ":"
end

-- The repositories a hook's notes are in, by name: the home first (a
-- run's own, or in a project's hook the project's first), then the
-- project's others in its order. None outside a project.
function M.repositories(env)
	local run = env and env.run or {}
	local home = (run.repos or {})[1]
	if home == nil then
		return {}
	end
	local names, seen = { home.name }, { [home.name] = true }
	for _, repo in ipairs(env.project and env.project.repos or run.repos) do
		if not seen[repo.name] then
			seen[repo.name] = true
			table.insert(names, repo.name)
		end
	end
	return names
end

-- The scopes of the hook `env` is of, opened: `{ repositories, home,
-- user }`, read now: a scope kept across an await may be behind its
-- files. `repositories` is each repository of the project that has a
-- folder, the home first, as `{ name, prefix, scope }`: `prefix` is what
-- its notes' ids start with, nothing for the home's. `home` is the
-- home's scope, where a new note goes, and `user` the user's, under
-- heiko's data folder; either may be missing. `files` is `host.files`
-- unless given.
function M.scopes(env, files)
	files = files or require("host").files
	local roots = files.roots()
	local scopes = { repositories = {} }
	for at, name in ipairs(M.repositories(env)) do
		local dir
		if at == 1 then
			dir = roots[M.REPOSITORY]
		else
			-- Another repository's folder, by the path the host gives.
			local root = files.repository(name)
			dir = root and (root .. "/" .. M.FOLDER)
		end
		if dir then
			local entry = { name = name, prefix = at == 1 and "" or M.qualifier(name), scope = M.open(files, dir) }
			table.insert(scopes.repositories, entry)
			if at == 1 then
				scopes.home = entry.scope
			end
		end
	end
	if roots[M.DATA] then
		scopes.user = M.open(files, roots[M.DATA])
	end
	return scopes
end

-- The repository of `scopes` the id `id` names, and the id within it:
-- the one its `@<repository>:` names, or the home for a bare id. Nil
-- and why when the project has no such repository.
function M.locate(scopes, id)
	if string.sub(id, 1, 1) == "@" then
		-- The longest name first: a name may hold a colon.
		local found
		for _, entry in ipairs(scopes.repositories) do
			local qualifier = M.qualifier(entry.name)
			if string.sub(id, 1, #qualifier) == qualifier and (found == nil or #entry.name > #found.name) then
				found = entry
			end
		end
		if found == nil then
			return nil, "`" .. id .. "` names no repository of this project"
		end
		return found, string.sub(id, #M.qualifier(found.name) + 1)
	end
	for _, entry in ipairs(scopes.repositories) do
		if entry.prefix == "" then
			return entry, id
		end
	end
	return nil, "there is no repository scope: this run is in no repository"
end

-- `id`, as a run reads it, as the notes page of the project names the
-- note: there a bare id is the project's first repository's, which a
-- run's home may not be. An id of the user's stays as it is.
function M.page_id(id, env)
	local home = M.repositories(env)[1]
	local first = env.project and env.project.repos[1] and env.project.repos[1].name
	if home == nil or first == nil or home == first or string.sub(id, 1, #M.USER) == M.USER then
		return id
	end
	if string.sub(id, 1, 1) ~= "@" then
		return M.qualifier(home) .. id
	end
	local qualifier = M.qualifier(first)
	if string.sub(id, 1, #qualifier) == qualifier then
		return string.sub(id, #qualifier + 1)
	end
	return id
end

-- Up to `limit` hits across the project's repositories and the user's
-- scope: the home's first, then each other repository's, then the
-- user's, each list best first, ids as `M.locate` reads them.
function M.search(scopes, query, limit, min_score)
	local hits = {}
	local function from(scope, prefix)
		for _, hit in ipairs(scope:search(query, limit, min_score)) do
			hit.id = prefix .. hit.id
			if hit.via then
				hit.via.from = prefix .. hit.via.from
			end
			table.insert(hits, hit)
		end
	end
	for _, entry in ipairs(scopes.repositories) do
		from(entry.scope, entry.prefix)
	end
	if scopes.user then
		from(scopes.user, M.USER)
	end
	while #hits > limit do
		table.remove(hits)
	end
	return hits
end

return M
